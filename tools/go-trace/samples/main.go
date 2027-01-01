package main

import (
	"errors"
	"flag"
	"fmt"
	"io"
	"os"
	"strconv"
	"strings"
	"unicode"
	"unicode/utf8"

	"golang.org/x/exp/trace"
)

const (
	maxBytes   = 256 << 20
	slabBytes  = 64 << 10
	maxTracks  = 8192
	maxSamples = 2_000_000
	maxDepth   = 1024
	maxLabel   = 16 << 10
	header     = "# Go execution trace recorded CPU stack observations; perf-script-compatible text.\n"
)

// Keep encoded output in bounded slabs until the trace reader reaches EOF.
// Rejecting an incomplete trace must not publish a partial sample report.
type output struct {
	blocks      [][]byte
	used, limit int
}

func (o *output) put(p []byte) error {
	if len(p) > o.limit-o.used {
		return errors.New("converted samples exceed output byte limit")
	}
	for len(p) != 0 {
		last := len(o.blocks) - 1
		if last < 0 || len(o.blocks[last]) == cap(o.blocks[last]) {
			o.blocks = append(o.blocks, make([]byte, 0, min(slabBytes, o.limit-o.used)))
			last++
		}
		b := o.blocks[last]
		n := min(len(p), cap(b)-len(b))
		o.blocks[last] = append(b, p[:n]...)
		o.used += n
		p = p[n:]
	}
	return nil
}

func (o *output) writeTo(w io.Writer) error {
	for _, block := range o.blocks {
		n, err := w.Write(block)
		if err != nil {
			return err
		}
		if n != len(block) {
			return io.ErrShortWrite
		}
	}
	return nil
}

type track struct {
	m trace.ThreadID
	g trace.GoID
}

type exporter struct {
	out                output
	tracks             map[track]struct{}
	scratch            []byte
	samples, withStack int
	sourceLines        bool
}

func newExporter(sourceLines bool, limit int) *exporter {
	return &exporter{out: output{limit: limit}, tracks: make(map[track]struct{}), sourceLines: sourceLines}
}

// The line-oriented format cannot safely represent arbitrary text. Reject
// timestamp-looking tokens (which a perf-script reader may parse as a
// header), control bytes, invalid UTF-8 and ambiguous surrounding space.
func safeLabel(s string) bool {
	if s == "" || len(s) > maxLabel || !utf8.ValidString(s) || strings.TrimSpace(s) != s {
		return false
	}
	for _, c := range s {
		if unicode.IsControl(c) || c == '\u2028' || c == '\u2029' {
			return false
		}
	}
	if !strings.Contains(s, ":") {
		return true
	}
	for token := range strings.FieldsSeq(s) {
		t, ok := strings.CutSuffix(token, ":")
		if !ok {
			continue
		}
		sec, frac, ok := strings.Cut(t, ".")
		if ok && digits(sec) && digits(frac) && len(frac) <= 9 {
			return false
		}
	}
	return true
}

func digits(s string) bool {
	if len(s) == 0 {
		return false
	}
	for i := range len(s) {
		if s[i] < '0' || s[i] > '9' {
			return false
		}
	}
	return true
}

// The perf-compatible importer strips +0xOFFSET from names. Do not silently
// change an actual recorded function spelling that happens to end that way.
func hasOffset(s string) bool {
	i := strings.LastIndex(s, "+0x")
	if i < 0 || i+3 == len(s) {
		return false
	}
	for _, c := range s[i+3:] {
		if !(c >= '0' && c <= '9' || c >= 'a' && c <= 'f' || c >= 'A' && c <= 'F') {
			return false
		}
	}
	return true
}

// Seconds and exactly nine decimal digits, not a floating-point clock.
func appendTime(dst []byte, at trace.Time) []byte {
	dst = strconv.AppendInt(dst, int64(at)/1_000_000_000, 10)
	dst = append(dst, '.')
	ns := int64(at) % 1_000_000_000
	for divisor := int64(100_000_000); divisor != 0; divisor /= 10 {
		dst = append(dst, byte('0'+ns/divisor%10))
	}
	return dst
}

func (e *exporter) sample(m trace.ThreadID, g trace.GoID, at trace.Time, frames []trace.StackFrame) error {
	if m < 0 || g < trace.NoGoroutine || at < 0 {
		return errors.New("sample has an unrepresentable recorded thread, goroutine or time")
	}
	if g <= 0 {
		g = trace.NoGoroutine
	} // g0 and no-goroutine are unknown attribution
	key := track{m, g}
	if _, ok := e.tracks[key]; !ok {
		if len(e.tracks) == maxTracks {
			return errors.New("more than 8192 sample tracks")
		}
		e.tracks[key] = struct{}{}
	}
	if e.samples == maxSamples {
		return errors.New("more than 2000000 stack observations")
	}
	b := append(e.scratch[:0], "Go trace G="...)
	if g == trace.NoGoroutine {
		b = append(b, "unknown"...)
	} else {
		b = strconv.AppendInt(b, int64(g), 10)
	}
	b = append(b, ' ')
	b = strconv.AppendInt(b, int64(m), 10)
	b = append(b, ' ')
	b = appendTime(b, at)
	b = append(b, ": go.trace.cpu:\n"...)
	if err := e.out.put(b); err != nil {
		return err
	}
	if len(frames) > maxDepth {
		return errors.New("sample stack depth exceeds 1024")
	}
	usable := 0
	for _, frame := range frames {
		// A zero-PC empty frame is a missing stack placeholder, not a call.
		if frame.PC == 0 && frame.Func == "" {
			continue
		}
		name := frame.Func
		if name == "" {
			name = "[unknown]" // existing importer retains the recorded PC
		} else {
			// These are reader-owned sentinels, not literal named functions.
			switch name {
			case "[unknown]", "??", "???", "[no stack]":
				return errors.New("ambiguous recorded function name")
			}
			if !safeLabel(name) || hasOffset(name) {
				return errors.New("unrepresentable recorded function name")
			}
		}
		b = append(b[:0], "    "...)
		b = strconv.AppendUint(b, frame.PC, 16)
		b = append(b, ' ')
		b = append(b, name...)
		b = append(b, " ([unknown])\n"...)
		if err := e.out.put(b); err != nil {
			return err
		}
		if e.sourceLines && frame.File != "" && frame.Line > 0 && frame.Line <= uint64(^uint32(0)) {
			if !safeLabel(frame.File) || strings.HasPrefix(frame.File, "#") {
				return errors.New("unrepresentable recorded source path")
			}
			b = append(b[:0], "        "...)
			b = append(b, frame.File...)
			b = append(b, ':')
			b = strconv.AppendUint(b, frame.Line, 10)
			b = append(b, '\n')
			if err := e.out.put(b); err != nil {
				return err
			}
		}
		usable++
	}
	if err := e.out.put([]byte{'\n'}); err != nil {
		return err
	}
	e.scratch = b[:0]
	e.samples++
	if usable > 0 {
		e.withStack++
	}
	return nil
}

func convert(in io.Reader, out, diag io.Writer, sourceLines bool) error {
	input := &io.LimitedReader{R: in, N: maxBytes + 1}
	reader, err := trace.NewReader(input)
	if err != nil {
		return err
	}
	e := newExporter(sourceLines, maxBytes)
	if err = e.out.put([]byte(header)); err != nil {
		return err
	}
	// Frame strings borrow the trace reader's tables. Reuse the bounded
	// slice and clear those references on every completed encoding.
	var frames []trace.StackFrame
	for {
		ev, err := reader.ReadEvent()
		if input.N == 0 {
			return errors.New("Go trace exceeds 256 MiB")
		}
		if err == io.EOF {
			break
		}
		if err != nil {
			return err
		}
		if ev.Kind() == trace.EventStackSample {
			for frame := range ev.Stack().Frames() {
				if len(frames) == maxDepth {
					return errors.New("sample stack depth exceeds 1024")
				}
				frames = append(frames, frame)
			}
			err := e.sample(ev.Thread(), ev.Goroutine(), ev.Time(), frames)
			clear(frames)
			frames = frames[:0]
			if err != nil {
				return err
			}
		}
	}
	if e.withStack == 0 {
		return errors.New("no recorded Go CPU samples with usable stacks")
	}
	if e.withStack != e.samples {
		fmt.Fprintf(diag, "go-trace samples: %d samples without stacks retained\n", e.samples-e.withStack)
	}
	return e.out.writeTo(out)
}

func main() {
	sourceLines := flag.Bool("source-lines", false, "retain recorded source paths and lines (may include private paths)")
	flag.Usage = func() {
		fmt.Fprintln(os.Stderr, "usage: go-trace samples [-source-lines] < input.trace > recorded-samples.perf.txt")
		flag.PrintDefaults()
	}
	flag.Parse()
	if flag.NArg() != 0 {
		flag.Usage()
		os.Exit(2)
	}
	if err := convert(os.Stdin, os.Stdout, os.Stderr, *sourceLines); err != nil {
		fmt.Fprintln(os.Stderr, "go-trace samples:", err)
		os.Exit(1)
	}
}

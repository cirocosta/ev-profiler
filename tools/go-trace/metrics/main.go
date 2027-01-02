// Command metrics inventories exact process-wide metric observations from a saved Go trace.
package main

import (
	"errors"
	"flag"
	"fmt"
	"io"
	"os"
	"strconv"

	"github.com/cirocosta/ev-profiler/tools/go-trace/internal/traceinput"
	"golang.org/x/exp/trace"
)

const (
	maxInput  = 256 << 20
	maxOutput = 128 << 20
	maxPoints = 1_000_000
	maxChunk  = 256 << 10
	header    = `{"schema":1,"points":[`
	footer    = "]}\n"
)

// The pinned trace reader's process-wide unsigned metric names. This is
// intentionally not an arbitrary label exporter or a sampled stack profile.
func knownMetric(name string) bool {
	switch name {
	case "/sched/gomaxprocs:threads", "/memory/classes/heap/objects:bytes", "/gc/heap/goal:bytes":
		return true
	default:
		return false
	}
}

// Decimal strings preserve the reader's exact int64/uint64 values, including
// values outside JSON consumers' exact f64 range. The checked names contain
// no characters needing JSON escaping.
func appendPoint(dst []byte, at trace.Time, name string, value uint64) []byte {
	dst = append(dst, `{"trace_time_ns":"`...)
	dst = strconv.AppendInt(dst, int64(at), 10)
	dst = append(dst, `","name":"`...)
	dst = append(dst, name...)
	dst = append(dst, `","value":"`...)
	dst = strconv.AppendUint(dst, value, 10)
	return append(dst, `"}`...)
}

func convert(in io.Reader, out io.Writer, selected string, inputLimit int64, outputLimit, pointLimit int) error {
	if selected != "" && !knownMetric(selected) {
		return errors.New("unknown Go trace metric")
	}
	if outputLimit < len(header)+len(footer) {
		return errors.New("Go metric catalog exceeds output byte limit")
	}
	input, reader, err := traceinput.Open(in, inputLimit)
	if err != nil {
		return err
	}
	body := append(make([]byte, 0, min(outputLimit, 4096)), header...)
	// Keep completed chunks until physical EOF validation. Geometric growth
	// minimizes sparse-catalog overhead; bounded chunks avoid recopying an
	// increasingly large contiguous document on dense captures.
	var chunks [][]byte
	remaining := outputLimit - len(header) - len(footer)
	points := 0
	// At most 19/20 decimal digits (plus a sign), three fixed metric names,
	// and the fixed JSON punctuation fit within this reusable stack buffer.
	var row [160]byte
	for {
		event, err := reader.ReadEvent()
		if input.N == 0 {
			return errors.New("Go trace exceeds input byte limit")
		}
		if err == io.EOF {
			if err := input.CheckEOF(); err != nil {
				return err
			}
			break
		}
		if err != nil {
			return err
		}
		if event.Kind() != trace.EventMetric {
			continue
		}
		m := event.Metric()
		if selected != "" && selected != m.Name {
			continue
		}
		if !knownMetric(m.Name) || m.Value.Kind() != trace.ValueUint64 {
			return errors.New("unsupported recorded Go trace metric")
		}
		if points == pointLimit {
			return errors.New("too many recorded Go trace metric points")
		}
		scratch := row[:0]
		if points != 0 {
			scratch = append(scratch, ',')
		}
		scratch = appendPoint(scratch, event.Time(), m.Name, m.Value.Uint64())
		if len(scratch) > remaining {
			return errors.New("Go metric catalog exceeds output byte limit")
		}
		if cap(body)-len(body) < len(scratch) {
			chunks = append(chunks, body)
			body = make([]byte, 0, min(remaining+len(footer), min(cap(body)*2, maxChunk)))
		}
		body = append(body, scratch...)
		remaining -= len(scratch)
		points++
	}
	if cap(body)-len(body) < len(footer) {
		chunks = append(chunks, body)
		body = make([]byte, 0, len(footer))
	}
	body = append(body, footer...)
	// Input validation is complete. No writes occur before this point.
	for _, chunk := range chunks {
		if err := writeChunk(out, chunk); err != nil {
			return err
		}
	}
	return writeChunk(out, body)
}

func writeChunk(out io.Writer, chunk []byte) error {
	n, err := out.Write(chunk)
	if err == nil && n != len(chunk) {
		return io.ErrShortWrite
	}
	return err
}

func main() {
	var selected string
	flag.StringVar(&selected, "metric", "", "retain only this exact metric name (default: all supported names)")
	flag.Usage = func() {
		fmt.Fprintln(os.Stderr, "usage: go-trace metrics [-metric NAME] < input.trace > metrics.json")
		flag.PrintDefaults()
	}
	flag.Parse()
	if flag.NArg() != 0 || (selected != "" && !knownMetric(selected)) {
		flag.Usage()
		os.Exit(2)
	}
	if err := convert(os.Stdin, os.Stdout, selected, maxInput, maxOutput, maxPoints); err != nil {
		fmt.Fprintln(os.Stderr, "go-trace metrics:", err)
		os.Exit(1)
	}
}

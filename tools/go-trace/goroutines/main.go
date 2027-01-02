// Command goroutines inventories observed Go goroutine lifecycle edges.
package main

import (
	"bufio"
	"encoding/json"
	"errors"
	"flag"
	"fmt"
	"io"
	"os"
	"strconv"
	"unicode/utf8"

	"github.com/cirocosta/ev-profiler/tools/go-trace/internal/traceinput"
	"golang.org/x/exp/trace"
)

const (
	maxInput      = 256 << 20
	maxEdges      = 200_000
	maxNameLength = 4096
	maxNameBytes  = 8 << 20
	maxBlock      = 4096
)

type edgeKind uint8

const (
	ignore edgeKind = iota
	observed
	created
	destroyed
)

func classify(from, to trace.GoState) edgeKind {
	switch {
	case from == to:
		return ignore
	case from == trace.GoUndetermined:
		return observed
	case from == trace.GoNotExist:
		return created
	case to == trace.GoNotExist:
		return destroyed
	default:
		return ignore
	}
}

var kindNames = [...]string{observed: "observed", created: "create", destroyed: "destroy"}
var stateNames = [...]string{
	trace.GoUndetermined: "undetermined",
	trace.GoNotExist:     "not-exist",
	trace.GoRunnable:     "runnable",
	trace.GoRunning:      "running",
	trace.GoWaiting:      "waiting",
	trace.GoSyscall:      "syscall",
}

type edge struct {
	at            trace.Time
	target, actor trace.GoID
	targetTop     string
	contextTop    string
	kind          edgeKind
	from, to      trace.GoState
}

// The first frame is the recorded innermost frame. An unresolved frame is
// not replaced with its caller or a name recovered from an executable.
func topName(stack trace.Stack) string {
	for f := range stack.Frames() {
		return f.Func
	}
	return ""
}

// Most users request only lifecycle edges, not names. Keep the fixed
// record compact and allocate parallel name columns only when needed.
type edgeRecord struct {
	at            trace.Time
	target, actor trace.GoID
	kind          edgeKind
	from, to      trace.GoState
}

type edgeNames struct{ target, context string }

type edgeBlock struct {
	rows  []edgeRecord
	names []edgeNames
}

type catalog struct {
	blocks           []edgeBlock
	count, nameBytes int
}

func (c *catalog) add(e edge, edgeLimit, nameLimit int) error {
	if c.count >= edgeLimit {
		return errors.New("too many recorded Go goroutine lifecycle edges")
	}
	if e.target < 0 || e.actor < trace.NoGoroutine {
		return errors.New("invalid goroutine identifier")
	}
	if e.kind == ignore || int(e.kind) >= len(kindNames) ||
		int(e.from) >= len(stateNames) || int(e.to) >= len(stateNames) {
		return errors.New("unknown goroutine lifecycle state")
	}
	for _, name := range []string{e.targetTop, e.contextTop} {
		if len(name) > maxNameLength || len(name) > nameLimit-c.nameBytes {
			return errors.New("Go goroutine function name byte limit exceeded")
		}
		if !utf8.ValidString(name) {
			return errors.New("Go goroutine function name is not valid UTF-8")
		}
		c.nameBytes += len(name)
	}
	last := len(c.blocks) - 1
	if last < 0 || len(c.blocks[last].rows) == cap(c.blocks[last].rows) {
		size := 8
		if last >= 0 {
			size = min(cap(c.blocks[last].rows)*2, maxBlock)
		}
		c.blocks = append(c.blocks, edgeBlock{rows: make([]edgeRecord, 0, min(size, edgeLimit-c.count))})
		last++
	}
	b := &c.blocks[last]
	if b.names == nil && (e.targetTop != "" || e.contextTop != "") {
		// Earlier rows in the block had no known names.
		b.names = make([]edgeNames, len(b.rows), cap(b.rows))
	}
	if b.names != nil {
		b.names = append(b.names, edgeNames{target: e.targetTop, context: e.contextTop})
	}
	b.rows = append(b.rows, edgeRecord{at: e.at, target: e.target, actor: e.actor, kind: e.kind, from: e.from, to: e.to})
	c.count++
	return nil
}

func appendName(dst []byte, name string) ([]byte, error) {
	for i := range len(name) {
		b := name[i]
		if b < 0x20 || b >= 0x7f || b == '"' || b == '\\' || b == '<' || b == '>' || b == '&' {
			encoded, err := json.Marshal(name)
			return append(dst, encoded...), err
		}
	}
	dst = append(dst, '"')
	dst = append(dst, name...)
	return append(dst, '"'), nil
}

func appendEdge(dst []byte, e edge) ([]byte, error) {
	dst = append(dst, `{"kind":"`...)
	dst = append(dst, kindNames[e.kind]...)
	dst = append(dst, `","trace_time_ns":"`...)
	dst = strconv.AppendInt(dst, int64(e.at), 10)
	dst = append(dst, `","goroutine_id":"`...)
	dst = strconv.AppendInt(dst, int64(e.target), 10)
	dst = append(dst, `","context_goroutine_id":"`...)
	dst = strconv.AppendInt(dst, int64(e.actor), 10)
	dst = append(dst, `","from":"`...)
	dst = append(dst, stateNames[e.from]...)
	dst = append(dst, `","to":"`...)
	dst = append(dst, stateNames[e.to]...)
	dst = append(dst, '"')
	if e.targetTop != "" {
		dst = append(dst, `,"target_top_function":`...)
		var err error
		dst, err = appendName(dst, e.targetTop)
		if err != nil {
			return nil, err
		}
	}
	if e.contextTop != "" {
		dst = append(dst, `,"context_top_function":`...)
		var err error
		dst, err = appendName(dst, e.contextTop)
		if err != nil {
			return nil, err
		}
	}
	return append(dst, '}'), nil
}

func convert(in io.Reader, out io.Writer, functions bool, inputLimit int64, edgeLimit, nameLimit int) error {
	if edgeLimit < 0 || nameLimit < 0 {
		return errors.New("negative Go goroutine catalog limit")
	}
	input, reader, err := traceinput.Open(in, inputLimit)
	if err != nil {
		return err
	}
	var c catalog
	for {
		ev, err := reader.ReadEvent()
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
		if ev.Kind() != trace.EventStateTransition {
			continue
		}
		st := ev.StateTransition()
		if st.Resource.Kind != trace.ResourceGoroutine {
			continue
		}
		from, to := st.Goroutine()
		kind := classify(from, to)
		if kind == ignore {
			continue
		}
		e := edge{at: ev.Time(), target: st.Resource.Goroutine(), actor: ev.Goroutine(), kind: kind, from: from, to: to}
		if functions {
			e.targetTop = topName(st.Stack)
			// Creation's event stack is the creator's context, not the
			// target's starting stack. Other lifecycle records do not
			// necessarily have a separate contextual stack.
			if kind == created {
				e.contextTop = topName(ev.Stack())
			}
		}
		if err := c.add(e, edgeLimit, nameLimit); err != nil {
			return err
		}
	}
	// Only publish after physical EOF and all catalog bounds are checked.
	// At most 200k fixed-size rows and 8 MiB name bytes (sixfold JSON
	// escaping expansion) also bound output size.
	return writeCatalog(out, &c)
}

// bufio may write a large escaped row directly to its underlying writer.
// A short write without an error must not be retried indefinitely.
type completeWriter struct{ io.Writer }

func (w completeWriter) Write(p []byte) (int, error) {
	n, err := w.Writer.Write(p)
	if err == nil && n != len(p) {
		err = io.ErrShortWrite
	}
	return n, err
}

func writeCatalog(out io.Writer, c *catalog) error {
	w := bufio.NewWriter(completeWriter{out})
	if _, err := w.WriteString(`{"schema":1,"edges":[`); err != nil {
		return err
	}
	buf := make([]byte, 0, 256)
	for j, block := range c.blocks {
		for i, r := range block.rows {
			e := edge{at: r.at, target: r.target, actor: r.actor, kind: r.kind, from: r.from, to: r.to}
			if block.names != nil {
				e.targetTop, e.contextTop = block.names[i].target, block.names[i].context
			}
			buf = buf[:0]
			if j != 0 || i != 0 {
				buf = append(buf, ',')
			}
			var err error
			buf, err = appendEdge(buf, e)
			if err != nil {
				return err
			}
			if _, err := w.Write(buf); err != nil {
				return err
			}
		}
	}
	if _, err := w.WriteString("]}\n"); err != nil {
		return err
	}
	return w.Flush()
}

func main() {
	functions := flag.Bool("functions", false, "include recorded top function names (may be private)")
	flag.Usage = func() {
		fmt.Fprintln(os.Stderr, "usage: go-trace goroutines [-functions] < input.trace > goroutines.json")
		flag.PrintDefaults()
	}
	flag.Parse()
	if flag.NArg() != 0 {
		flag.Usage()
		os.Exit(2)
	}
	if err := convert(os.Stdin, os.Stdout, *functions, maxInput, maxEdges, maxNameBytes); err != nil {
		fmt.Fprintln(os.Stderr, "go-trace goroutines:", err)
		os.Exit(1)
	}
}

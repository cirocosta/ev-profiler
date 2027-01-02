// Command tasks inventories native Go task begin and end observations.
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
	maxTypeBytes  = 8 << 20
	maxTypeLength = 4096
)

type edge struct {
	at         trace.Time
	id, parent trace.TaskID
	actor      trace.GoID
	name       string
	begin      bool
}

type catalog struct {
	edges     []edge
	typeBytes int
}

func (c *catalog) add(e edge, edgeLimit, typeLimit int) error {
	if len(c.edges) >= edgeLimit {
		return errors.New("too many recorded Go task edges")
	}
	if len(e.name) > maxTypeLength || len(e.name) > typeLimit-c.typeBytes {
		return errors.New("Go task type byte limit exceeded")
	}
	if !utf8.ValidString(e.name) {
		return errors.New("Go task type is not valid UTF-8")
	}
	c.edges = append(c.edges, e)
	c.typeBytes += len(e.name)
	return nil
}

// JSON has a single variable string. Numeric identifiers and timestamps
// are retained as exact decimal strings rather than rounded doubles.
func appendEdge(dst []byte, e edge) ([]byte, error) {
	dst = append(dst, `{"kind":"`...)
	if e.begin {
		dst = append(dst, "begin"...)
	} else {
		dst = append(dst, "end"...)
	}
	dst = append(dst, `","trace_time_ns":"`...)
	dst = strconv.AppendInt(dst, int64(e.at), 10)
	dst = append(dst, `","task_id":"`...)
	dst = strconv.AppendUint(dst, uint64(e.id), 10)
	dst = append(dst, `","parent_task_id":"`...)
	dst = strconv.AppendUint(dst, uint64(e.parent), 10)
	dst = append(dst, `","goroutine_id":"`...)
	dst = strconv.AppendInt(dst, int64(e.actor), 10)
	dst = append(dst, `","type":`...)
	dst, err := appendType(dst, e.name)
	if err != nil {
		return nil, err
	}
	return append(dst, '}'), nil
}

// Most instrumentation uses short printable ASCII types. Preserve the
// standard encoder bytes, including its HTML escaping, for all other
// strings rather than maintaining a second general JSON encoder.
func appendType(dst []byte, name string) ([]byte, error) {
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

func convert(in io.Reader, out io.Writer, inputLimit int64, edgeLimit, typeLimit int) error {
	input, reader, err := traceinput.Open(in, inputLimit)
	if err != nil {
		return err
	}
	var c catalog
	for {
		e, err := reader.ReadEvent()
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
		kind := e.Kind()
		if kind != trace.EventTaskBegin && kind != trace.EventTaskEnd {
			continue
		}
		t := e.Task()
		if err := c.add(edge{at: e.Time(), id: t.ID, parent: t.Parent, actor: e.Goroutine(), name: t.Type, begin: kind == trace.EventTaskBegin}, edgeLimit, typeLimit); err != nil {
			return err
		}
	}
	// Do not publish any metadata before verified physical EOF. The edge
	// count and cumulative UTF-8 type bytes bound both catalog and encoded
	// output; JSON escaping expands by at most six times the type bytes.
	w := bufio.NewWriter(out)
	if _, err := w.WriteString(`{"schema":1,"edges":[`); err != nil {
		return err
	}
	var buf [256]byte
	for i, e := range c.edges {
		row := buf[:0]
		if i != 0 {
			row = append(row, ',')
		}
		row, err := appendEdge(row, e)
		if err != nil {
			return err
		}
		if _, err := w.Write(row); err != nil {
			return err
		}
	}
	if _, err := w.WriteString("]}\n"); err != nil {
		return err
	}
	return w.Flush()
}

func main() {
	flag.Usage = func() { fmt.Fprintln(os.Stderr, "usage: go-trace tasks < input.trace > tasks.json") }
	flag.Parse()
	if flag.NArg() != 0 {
		flag.Usage()
		os.Exit(2)
	}
	if err := convert(os.Stdin, os.Stdout, maxInput, maxEdges, maxTypeBytes); err != nil {
		fmt.Fprintln(os.Stderr, "go-trace tasks:", err)
		os.Exit(1)
	}
}

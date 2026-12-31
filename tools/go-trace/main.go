// Command go-trace converts complete Go user regions to Chrome trace events.
package main

import (
	"bufio"
	"encoding/json"
	"errors"
	"flag"
	"fmt"
	"io"
	"os"
	"unicode/utf8"

	"golang.org/x/exp/trace"
)

// keep the conversion within the input and interval limits of ev-profiler.
const (
	maxBytes  = 256 << 20
	maxTracks = 8192
	maxSpans  = 2_000_000
	maxDepth  = 1024
	header    = `{"traceEvents":[{"ph":"M","pid":1,"name":"process_name","args":{"name":"Go"}}`
	footer    = "]}\n"
)

type event struct {
	Phase    string      `json:"ph"`
	PID      int         `json:"pid"`
	G        trace.GoID  `json:"tid"`
	Time     json.Number `json:"ts,omitempty"`
	Name     string      `json:"name,omitempty"`
	Category string      `json:"cat,omitempty"`
	Args     any         `json:"args,omitempty"`
}

type openRegion struct {
	region trace.Region
	index  int
}

type converter struct {
	open map[trace.GoID][]openRegion
	// keep only the encoded events until the reader validates the last
	// generation. a trace.Event would also keep its stack and string tables.
	events                [][]byte
	remaining             int
	starts, unmatchedEnds int
}

func newConverter() *converter {
	return &converter{
		open:      make(map[trace.GoID][]openRegion),
		remaining: maxBytes - len(header) - len(footer),
	}
}

func (c *converter) emit(e event) error {
	if !utf8.ValidString(e.Name) {
		return errors.New("event name is not UTF-8")
	}
	e.PID = 1
	data, err := json.Marshal(e)
	if err != nil {
		return err
	}
	if len(data)+1 > c.remaining {
		return errors.New("converted trace exceeds 256 MiB")
	}
	c.remaining -= len(data) + 1 // separator
	c.events = append(c.events, data)
	return nil
}

// Chrome measures microseconds. preserve every nanosecond, even above 2^53.
func timestamp(t trace.Time) json.Number {
	return json.Number(fmt.Sprintf("%d.%03d", t/1000, t%1000))
}

func (c *converter) accept(e trace.Event) error {
	if e.Kind() != trace.EventRegionBegin && e.Kind() != trace.EventRegionEnd {
		return nil
	}
	g, region := e.Goroutine(), e.Region()
	if g < 0 || e.Time() < 0 {
		return errors.New("invalid Go region goroutine or timestamp")
	}
	stack, seen := c.open[g]
	if e.Kind() == trace.EventRegionBegin {
		if !seen {
			if len(c.open) == maxTracks {
				return errors.New("more than 8192 goroutine tracks")
			}
			if err := c.emit(event{
				Phase: "M", G: g, Name: "thread_name", Args: map[string]string{"name": "Goroutine"},
			}); err != nil {
				return err
			}
		}
		if len(stack) == maxDepth {
			return errors.New("region depth exceeds 1024")
		}
		if c.starts == maxSpans {
			return errors.New("more than 2000000 spans")
		}
		c.starts++
		c.open[g] = append(stack, openRegion{region, len(c.events)})
		return c.emit(event{
			Phase: "B", G: g, Time: timestamp(e.Time()), Name: region.Type, Category: "go.region",
			Args: map[string]trace.TaskID{"task_id": region.Task},
		})
	}
	if len(stack) == 0 {
		c.unmatchedEnds++
		return nil
	}
	last := len(stack) - 1
	if stack[last].region != region {
		return fmt.Errorf("mismatched region end on goroutine %d", g)
	}
	stack[last] = openRegion{}
	c.open[g] = stack[:last]
	return c.emit(event{Phase: "E", G: g, Time: timestamp(e.Time())})
}

func (c *converter) finish(out, diag io.Writer) error {
	// a capture may start or stop inside a region. drop only the unmatched
	// edges, keeping complete children even when their parent is missing.
	unmatched := 0
	for _, stack := range c.open {
		unmatched += len(stack)
		for _, r := range stack {
			c.events[r.index] = nil
		}
	}
	if unmatched != 0 || c.unmatchedEnds != 0 {
		fmt.Fprintf(diag, "go-trace: skipped incomplete regions (unmatched begins=%d, unmatched ends=%d)\n", unmatched, c.unmatchedEnds)
	}
	if unmatched == c.starts {
		return errors.New("no complete Go regions")
	}
	w := bufio.NewWriter(out)
	w.WriteString(header)
	for _, e := range c.events {
		if e != nil {
			w.WriteByte(',')
			w.Write(e)
		}
	}
	w.WriteString(footer)
	return w.Flush()
}

func convert(in io.Reader, out, diag io.Writer) error {
	input := &io.LimitedReader{R: in, N: maxBytes + 1}
	r, err := trace.NewReader(input)
	if err != nil {
		return err
	}
	c := newConverter()
	for {
		e, err := r.ReadEvent()
		if input.N == 0 {
			return errors.New("Go trace exceeds 256 MiB")
		}
		if err == io.EOF {
			return c.finish(out, diag)
		}
		if err != nil {
			return err
		}
		if err := c.accept(e); err != nil {
			return err
		}
	}
}

func main() {
	flag.Usage = func() { fmt.Fprintln(os.Stderr, "usage: go-trace < input.trace > regions.json") }
	flag.Parse()
	if flag.NArg() != 0 {
		flag.Usage()
		os.Exit(2)
	}
	if err := convert(os.Stdin, os.Stdout, os.Stderr); err != nil {
		fmt.Fprintln(os.Stderr, "go-trace:", err)
		os.Exit(1)
	}
}

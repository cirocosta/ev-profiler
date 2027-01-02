// Command go-trace converts Go execution traces to Chrome trace events.
package main

import (
	"bufio"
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
	Phase    string     `json:"ph"`
	PID      int        `json:"pid"`
	G        trace.GoID `json:"tid"`
	Time     eventTime  `json:"ts,omitzero"`
	Name     string     `json:"name,omitempty"`
	Category string     `json:"cat,omitempty"`
	Scope    string     `json:"s,omitempty"`
	Args     any        `json:"args,omitempty"`
}

// These are the only argument objects emitted by this converter. Typed
// values preserve zero-valued IDs without allocating one-entry maps.
type threadNameArgs struct {
	Name string `json:"name"`
}
type regionArgs struct {
	TaskID trace.TaskID `json:"task_id"`
}
type wakeArgs struct {
	WakerID trace.GoID `json:"waker_id"`
}
type sourceArgs struct {
	File string `json:"ev_profiler_source_file"`
	Line uint32 `json:"ev_profiler_source_line"`
}

type openRegion struct {
	region trace.Region
	index  int
}

type options struct {
	syscalls    bool
	wakes       bool
	sourceLines bool
	stw         bool
	gcAssists   bool
	gcMark      bool
	blocks      bool
	runnable    bool
	logPoints   logPoints
	pairCheck   *pairSpec
}

type converter struct {
	opts                 options
	open                 map[trace.GoID][]openRegion
	pending              map[trace.GoID]interval
	unmatchedExits       int
	syscallsWithoutStack int
	wakesWithoutStack    int

	// keep only the encoded events until the reader validates the last
	// generation. a trace.Event would also keep its stack and string tables.
	events                 eventRanges
	chunks                 [][]byte
	scratch                []byte
	sourceScratch          sourceArgs
	taskScratch            regionArgs
	frameScratch           []trace.StackFrame
	remaining              int
	starts, unmatchedEnds  int
	marks                  int
	pairs                  *pairTracker
	hasEnd                 bool
	blocksWithoutStack     int
	unmatchedBlockExits    int
	unmatchedRunnableExits int
}

func newConverter(opts options) *converter {
	c := &converter{
		opts:      opts,
		open:      make(map[trace.GoID][]openRegion),
		pending:   make(map[trace.GoID]interval),
		remaining: maxBytes - len(header) - len(footer),
	}
	if opts.pairCheck != nil {
		c.pairs = &pairTracker{spec: *opts.pairCheck, tasks: make(map[trace.TaskID]pairState)}
	}
	return c
}

func (c *converter) prepare(g trace.GoID, depth int) error {
	if len(c.open[g])+depth > maxDepth {
		return errors.New("span depth exceeds 1024")
	}
	if c.starts+depth > maxSpans {
		return errors.New("more than 2000000 spans")
	}
	if c.marks != 0 && 2*(c.starts+depth)+c.marks > 2*maxSpans {
		return errors.New("more than 4000000 span boundaries and points")
	}
	c.starts += depth
	return c.ensureTrack(g)
}

func (c *converter) ensureTrack(g trace.GoID) error {
	if _, seen := c.open[g]; seen {
		return nil
	}
	if len(c.open) == maxTracks {
		return errors.New("more than 8192 goroutine tracks")
	}
	c.open[g] = nil
	return c.emit(event{
		Phase: "M", G: g, Name: "thread_name", Args: threadNameArgs{Name: "Goroutine"},
	})
}

func (c *converter) emit(e event) error {
	if !utf8.ValidString(e.Name) {
		return errors.New("event name is not UTF-8")
	}
	// A valid UTF-8 name cannot get shorter when JSON encoded. Avoid allocating
	// scratch for an event that already exceeds the remaining byte budget.
	if len(e.Name) > c.remaining {
		return errors.New("converted trace exceeds 256 MiB")
	}
	e.PID = 1
	data, err := appendEvent(c.scratch[:0], e)
	if err != nil {
		return err
	}
	if len(data) >= c.remaining {
		return errors.New("converted trace exceeds 256 MiB")
	}
	// Reuse encoding scratch for ordinary events; do not retain a large
	// event's temporary capacity after copying it into its final slab.
	if cap(data) <= 64<<10 {
		c.scratch = data[:0]
	} else {
		c.scratch = nil
	}
	// Every event already spends one separator byte. Store it with the
	// payload so adjacent retained events can be written as one slab range.
	needed := len(data) + 1
	last := len(c.chunks) - 1
	if last < 0 || needed > cap(c.chunks[last])-len(c.chunks[last]) {
		size := min(512<<min(len(c.chunks), 7), c.remaining)
		// Events larger than half a slab get an exact allocation including
		// their separator, so medium-sized events cannot waste half a slab each.
		if needed > size/2 {
			size = needed
		}
		c.chunks = append(c.chunks, make([]byte, 0, size))
		last++
	}
	c.chunks[last] = append(c.chunks[last], ',')
	// Keep existing offsets around the JSON payload, not the separator.
	start := len(c.chunks[last])
	c.chunks[last] = append(c.chunks[last], data...)
	c.events.append(eventRange{uint32(last), uint32(start), uint32(len(c.chunks[last]))})
	c.remaining -= needed
	if e.Phase == "E" {
		c.hasEnd = true
	}
	return nil
}

// Task arguments also live only until synchronous encoding. Reuse their
// typed storage instead of allocating an interface box for every large ID.
func (c *converter) emitTask(e event, task trace.TaskID) error {
	c.taskScratch = regionArgs{TaskID: task}
	e.Args = &c.taskScratch
	err := c.emit(e)
	c.taskScratch = regionArgs{}
	return err
}

// Source arguments live only until emit has synchronously encoded the event.
// Reusing this typed value avoids allocating an interface box per stack frame.
func (c *converter) emitSource(e event, file string, line uint32) error {
	c.sourceScratch = sourceArgs{File: file, Line: line}
	e.Args = &c.sourceScratch
	err := c.emit(e)
	// Do not keep the Go trace reader's string table alive.
	c.sourceScratch = sourceArgs{}
	return err
}

// Encoded decimal microseconds, produced only from validated nonnegative
// trace nanoseconds. At most 16 integer digits, a dot and 3 fractional
// digits. The zero value omits the timestamp (metadata events only).
type eventTime struct {
	text [20]byte
	n    uint8
}

func (t eventTime) IsZero() bool { return t.n == 0 }

func (t eventTime) MarshalJSON() ([]byte, error) {
	if t.IsZero() {
		return []byte("null"), nil
	}
	return t.text[:t.n], nil
}

// Chrome measures microseconds. Preserve every nanosecond, even above
// 2^53, without allocating a string for every transition.
func timestamp(t trace.Time) eventTime {
	var result eventTime
	b := strconv.AppendInt(result.text[:0], int64(t)/1000, 10)
	r := t % 1000
	b = append(b, '.', byte('0'+r/100), byte('0'+r/10%10), byte('0'+r%10))
	result.n = uint8(len(b))
	return result
}

func (c *converter) accept(e trace.Event) error {
	if (c.opts.syscalls || c.opts.wakes || c.opts.blocks || c.opts.runnable) && e.Kind() == trace.EventStateTransition {
		return c.transition(e)
	}
	if len(c.opts.logPoints) != 0 && e.Kind() == trace.EventLog {
		return c.logPoint(e)
	}
	if e.Kind() != trace.EventRegionBegin && e.Kind() != trace.EventRegionEnd {
		return nil
	}
	g, region := e.Goroutine(), e.Region()
	if g < 0 || e.Time() < 0 {
		return errors.New("invalid Go region goroutine or timestamp")
	}
	// Chrome ends always pop the innermost frame. a crossing region
	// would close the state stack at the wrong timestamp.
	if s, active := c.pending[g]; active {
		return fmt.Errorf("region boundary during %s on goroutine %d", s.state, g)
	}
	stack := c.open[g]
	if e.Kind() == trace.EventRegionBegin {
		if err := c.prepare(g, 1); err != nil {
			return err
		}
		c.open[g] = append(stack, openRegion{region, c.events.len()})
		return c.emitTask(event{
			Phase: "B", G: g, Time: timestamp(e.Time()), Name: region.Type, Category: "go.region",
		}, region.Task)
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
			c.events.discard(r.index, 1)
		}
	}
	if unmatched != 0 || c.unmatchedEnds != 0 {
		fmt.Fprintf(diag, "go-trace: skipped incomplete regions (unmatched begins=%d, unmatched ends=%d)\n", unmatched, c.unmatchedEnds)
	}
	var syscalls, wakes, blocks int
	for _, s := range c.pending {
		c.events.discard(s.first, s.depth)
		switch s.state {
		case trace.GoSyscall:
			syscalls++
		case trace.GoWaiting:
			blocks++
		default:
			wakes++
		}
	}
	if syscalls != 0 || c.unmatchedExits != 0 || c.syscallsWithoutStack != 0 {
		fmt.Fprintf(diag, "go-trace: syscalls (unmatched entries=%d, unmatched exits=%d, complete without stack=%d)\n", syscalls, c.unmatchedExits, c.syscallsWithoutStack)
	}
	if c.opts.runnable {
		if wakes != 0 || c.unmatchedRunnableExits != 0 || c.wakesWithoutStack != 0 {
			fmt.Fprintf(diag, "go-trace: runnable (unmatched entries=%d, unmatched exits=%d, complete without stack=%d)\n", wakes, c.unmatchedRunnableExits, c.wakesWithoutStack)
		}
	} else if wakes != 0 || c.wakesWithoutStack != 0 {
		fmt.Fprintf(diag, "go-trace: wake-to-run (incomplete wakes=%d, complete without stack=%d)\n", wakes, c.wakesWithoutStack)
	}
	if blocks != 0 || c.unmatchedBlockExits != 0 || c.blocksWithoutStack != 0 {
		fmt.Fprintf(diag, "go-trace: blocks (unmatched entries=%d, unmatched exits=%d, complete without stack=%d)\n", blocks, c.unmatchedBlockExits, c.blocksWithoutStack)
	}
	if c.pairs != nil {
		c.pairs.report(diag)
	}
	if !c.hasEnd && c.marks == 0 {
		if len(c.opts.logPoints) != 0 {
			return errors.New("no complete Go intervals or selected log points")
		}
		return errors.New("no complete Go intervals")
	}
	w := bufio.NewWriter(out)
	w.WriteString(header)
	// The header includes the first metadata event, so every retained
	// event needs its leading comma. Coalesce within a slab only when
	// the next payload starts immediately after the previous end and
	// the next comma; a discarded event leaves a gap in these offsets.
	var run eventRange
	flush := func() {
		if run.end != 0 {
			w.Write(c.chunks[run.chunk][run.start-1 : run.end])
		}
	}
	writeBlock := func(block []eventRange) {
		for _, e := range block {
			if e.end == 0 {
				continue
			}
			if run.end != 0 && e.chunk == run.chunk && e.start == run.end+1 {
				run.end = e.end
				continue
			}
			flush()
			run = e
		}
	}
	writeBlock(c.events.first)
	for _, block := range c.events.rest {
		writeBlock(block)
	}
	flush()
	w.WriteString(footer)
	return w.Flush()
}

func convert(in io.Reader, out, diag io.Writer, opts options) error {
	input, r, err := traceinput.Open(in, maxBytes)
	if err != nil {
		return err
	}
	c := newConverter(opts)
	if opts.stw || opts.gcAssists || opts.gcMark {
		return convertRuntimeRanges(input, r, c, out, diag)
	}
	for {
		e, err := r.ReadEvent()
		if input.N == 0 {
			return errors.New("Go trace exceeds 256 MiB")
		}
		if err == io.EOF {
			if err := input.CheckEOF(); err != nil {
				return err
			}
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
	var opts options
	flag.BoolVar(&opts.gcAssists, "gc-assists", false, "include recorded GC mark-assist intervals on separate actor lanes")
	flag.BoolVar(&opts.gcMark, "gc-mark", false, "include recorded GC concurrent mark ranges on a separate global lane")
	flag.BoolVar(&opts.stw, "stw", false, "include recorded stop-the-world intervals on a separate runtime lane")
	flag.BoolVar(&opts.syscalls, "syscalls", false, "include syscall intervals and entry stacks")
	flag.BoolVar(&opts.wakes, "wakes", false, "include wake-to-run delays and waking stacks")
	flag.BoolVar(&opts.runnable, "runnable", false, "include all observed runnable-to-running intervals (includes wakes)")
	flag.BoolVar(&opts.blocks, "blocks", false, "include recorded running-to-waiting intervals and blocking stacks")
	flag.BoolVar(&opts.sourceLines, "source-lines", false, "retain recorded source paths and lines in state stacks (may include private paths)")
	flag.Var(&opts.logPoints, "log-point", "retain an exact CATEGORY=MESSAGE log point (repeatable, may include private data)")
	var pairStart, pairEnd string
	flag.Func("check-log-pair-start", "selected CATEGORY=MESSAGE marking one task start", func(value string) error { return setEndpoint(&pairStart, value) })
	flag.Func("check-log-pair-end", "selected CATEGORY=MESSAGE marking one task end", func(value string) error { return setEndpoint(&pairEnd, value) })

	flag.Usage = func() {
		fmt.Fprintln(os.Stderr, "usage: go-trace [options] < input.trace > events.json")
		flag.PrintDefaults()
	}
	flag.Parse()
	if flag.NArg() != 0 {
		flag.Usage()
		os.Exit(2)
	}
	if err := opts.setPairCheck(pairStart, pairEnd); err != nil {
		fmt.Fprintln(os.Stderr, "go-trace:", err)
		os.Exit(2)
	}
	if err := convert(os.Stdin, os.Stdout, os.Stderr, opts); err != nil {
		fmt.Fprintln(os.Stderr, "go-trace:", err)
		os.Exit(1)
	}
}

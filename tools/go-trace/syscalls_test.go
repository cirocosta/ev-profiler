package main

import (
	"bytes"
	"encoding/json"
	"fmt"
	"io"
	"maps"
	"strings"
	"testing"

	"golang.org/x/exp/trace"
)

// Decode only the fields inspected by these tests, not internal encoder types.
type decodedStateEvent struct {
	Phase string `json:"ph"`
	Name  string `json:"name"`
	Args  any    `json:"args"`
}

func transition(t *testing.T, at trace.Time, actor, target trace.GoID, from, to trace.GoState, names ...string) trace.Event {
	t.Helper()
	var frames []trace.StackFrame
	for i, name := range names {
		frames = append(frames, trace.StackFrame{PC: uint64(i + 1), Func: name})
	}
	e, err := trace.MakeEvent(trace.EventConfig[trace.StateTransition]{
		Kind: trace.EventStateTransition, Time: at, Goroutine: actor,
		Stack: trace.MakeStack(frames), Details: trace.MakeGoStateTransition(target, from, to),
	})
	if err != nil {
		t.Fatal(err)
	}
	return e
}

func render(t *testing.T, c interface {
	accept(trace.Event) error
	finish(io.Writer, io.Writer) error
}, events ...trace.Event) ([]byte, string) {
	t.Helper()
	for _, e := range events {
		if err := c.accept(e); err != nil {
			t.Fatal(err)
		}
	}
	var out, diag bytes.Buffer
	if err := c.finish(&out, &diag); err != nil {
		t.Fatalf("%v: %s", err, &diag)
	}
	return out.Bytes(), diag.String()
}

func checkStacks(t *testing.T, data []byte, want map[string]int) {
	t.Helper()
	var result struct {
		Stacks struct {
			Rows []struct {
				Own    int
				Frames []struct{ Name string }
			}
		}
	}
	query(t, data, &result, "stacks", "--track", "all", "--limit", "0")
	got := make(map[string]int)
	for _, row := range result.Stacks.Rows {
		var names []string
		for _, f := range row.Frames {
			names = append(names, f.Name)
		}
		got[strings.Join(names, " > ")] += row.Own
	}
	if !maps.Equal(got, want) {
		t.Fatalf("got %v, want %v", got, want)
	}
}

func TestSyscallStacks(t *testing.T) {
	const run, sys = trace.GoRunning, trace.GoSyscall
	const begin, end = trace.EventRegionBegin, trace.EventRegionEnd
	enter := func(at trace.Time, g trace.GoID) trace.Event {
		return transition(t, at, g, g, run, sys, "syscall.Fsync", "main.sync")
	}
	data, diag := render(t, newConverter(options{syscalls: true}),
		region(t, begin, 7, 1, 10, 0, "first"),
		enter(12, 7),
		enter(13, 8),
		transition(t, 14, 7, 7, sys, sys),
		transition(t, 16, 7, 7, sys, trace.GoRunnable),
		transition(t, 21, 8, 8, sys, run),
		transition(t, 25, trace.NoGoroutine, 7, trace.GoRunnable, run),
		region(t, end, 7, 2, 26, 0, "first"),
		region(t, begin, 7, 2, 27, 0, "second"),
		enter(28, 7),
		transition(t, 35, 7, 7, sys, run),
		region(t, end, 7, 2, 38, 0, "second"),
		region(t, begin, 7, 2, 40, 0, "first"),
		enter(41, 7),
		transition(t, 50, 7, 7, sys, run),
		region(t, end, 7, 2, 51, 0, "first"),
	)
	if diag != "" {
		t.Fatal(diag)
	}
	// the nine runnable nanoseconds stay in the region's remainder.
	const path = "syscall.Fsync > main.sync > Go syscall"
	checkStacks(t, data, map[string]int{
		path + " > first":  4 + 9,
		path + " > second": 7,
		path:               8,
		"first":            14,
		"second":           4,
	})
}

func TestSyscallBoundaries(t *testing.T) {
	const run, sys = trace.GoRunning, trace.GoSyscall
	data, diag := render(t, newConverter(options{syscalls: true}),
		transition(t, 1, 6, 6, trace.GoUndetermined, sys, "before"),
		transition(t, 2, 6, 6, sys, run),
		transition(t, 3, 7, 7, run, sys, "pending", "outer"),
		transition(t, 4, 8, 8, run, sys),
		transition(t, 9, 8, 8, sys, run),
	)
	if !strings.Contains(diag, "unmatched entries=1, unmatched exits=1, complete without stack=1") {
		t.Fatal(diag)
	}
	if bytes.Contains(data, []byte("pending")) || bytes.Contains(data, []byte("outer")) || bytes.Contains(data, []byte("before")) {
		t.Fatalf("kept incomplete calls: %s", data)
	}
	checkStacks(t, data, map[string]int{"Go syscall": 5})
}

func TestSyscallsOptIn(t *testing.T) {
	data, diag := render(t, newConverter(options{}),
		region(t, trace.EventRegionBegin, 7, 1, 1, 0, "work"),
		transition(t, 2, 7, 7, trace.GoRunning, trace.GoSyscall, "syscall.Fsync"),
		transition(t, 3, 7, 7, trace.GoSyscall, trace.GoRunning),
		region(t, trace.EventRegionEnd, 7, 1, 4, 0, "work"),
	)
	if diag != "" || bytes.Contains(data, []byte("syscall")) {
		t.Fatalf("unexpected syscall output: %s %s", data, diag)
	}
}

func TestRejectRegionBoundaryInsideSyscall(t *testing.T) {
	for _, kind := range []trace.EventKind{trace.EventRegionBegin, trace.EventRegionEnd} {
		t.Run(kind.String(), func(t *testing.T) {
			c := newConverter(options{syscalls: true})
			if err := c.accept(region(t, trace.EventRegionBegin, 7, 1, 10, 0, "work")); err != nil {
				t.Fatal(err)
			}
			if err := c.accept(transition(t, 12, 7, 7, trace.GoRunning, trace.GoSyscall, "leaf")); err != nil {
				t.Fatal(err)
			}
			if err := c.accept(region(t, kind, 7, 1, 16, 0, "work")); err == nil {
				t.Fatal("accepted a region boundary inside a syscall on the same goroutine")
			}
		})
	}
}

func TestStackLimitsIncludeStateAndFrames(t *testing.T) {
	e := transition(t, 1, 7, 7, trace.GoRunning, trace.GoSyscall, "leaf", "root")
	for name, setup := range map[string]func(*converter){
		"spans": func(c *converter) { c.starts = maxSpans - 2 },
		"depth": func(c *converter) { c.open[7] = make([]openRegion, maxDepth-2) },
	} {
		t.Run(name, func(t *testing.T) {
			c := newConverter(options{syscalls: true})
			setup(c)
			if err := c.accept(e); err == nil {
				t.Fatal("accepted an over-limit stack")
			}
		})
	}
}

func TestSourceLineOptInPreservesStateStackIdentity(t *testing.T) {
	enter := func(at trace.Time, line uint64, file string) trace.Event {
		t.Helper()
		ev, err := trace.MakeEvent(trace.EventConfig[trace.StateTransition]{
			Kind: trace.EventStateTransition, Time: at, Goroutine: 7,
			Stack: trace.MakeStack([]trace.StackFrame{
				{PC: 1, Func: "syscall.Fsync", File: "syscall.go", Line: 10},
				{PC: 2, Func: "main.work", File: file, Line: line},
			}),
			Details: trace.MakeGoStateTransition(7, trace.GoRunning, trace.GoSyscall),
		})
		if err != nil {
			t.Fatal(err)
		}
		return ev
	}
	events := []trace.Event{
		enter(1, 6, "fixture.go"), transition(t, 4, 7, 7, trace.GoSyscall, trace.GoRunning),
		enter(5, 8, "fixture.go"), transition(t, 9, 7, 7, trace.GoSyscall, trace.GoRunning),
		enter(10, uint64(^uint32(0))+1, "fixture.go"), transition(t, 15, 7, 7, trace.GoSyscall, trace.GoRunning),
	}
	plain, diag := render(t, newConverter(options{syscalls: true}), events...)
	if diag != "" || bytes.Contains(plain, []byte("ev_profiler_source_file")) {
		t.Fatalf("default output: %s", plain)
	}
	located, diag := render(t, newConverter(options{syscalls: true, sourceLines: true}), events...)
	if diag != "" {
		t.Fatal(diag)
	}
	var exported struct {
		Events []decodedStateEvent `json:"traceEvents"`
	}
	if err := json.Unmarshal(located, &exported); err != nil {
		t.Fatal(err)
	}
	var lines []float64
	for _, ev := range exported.Events {
		if ev.Name == "main.work" {
			if args, ok := ev.Args.(map[string]any); ok {
				lines = append(lines, args["ev_profiler_source_line"].(float64))
			}
		}
	}
	if len(lines) != 2 || lines[0] != 6 || lines[1] != 8 {
		t.Fatalf("lines: %v", lines)
	}
	checkStacks(t, plain, map[string]int{"syscall.Fsync > main.work > Go syscall": 12})
	checkStacks(t, located, map[string]int{"syscall.Fsync > main.work > Go syscall": 12})
	var result struct {
		Stacks struct {
			Rows []struct {
				Own    int
				Frames []struct {
					Name   string
					Line   uint32
					Origin string `json:"source_line_origin"`
				}
			}
		}
	}
	query(t, located, &result, "stacks", "--track", "all", "--limit", "0")
	got := map[uint32]int{}
	for _, row := range result.Stacks.Rows {
		for _, frame := range row.Frames {
			if frame.Name == "main.work" {
				if frame.Line != 0 && frame.Origin != "observed" {
					t.Fatal(frame)
				}
				got[frame.Line] += row.Own
			}
		}
	}
	if want := map[uint32]int{6: 3, 8: 4, 0: 5}; !maps.Equal(got, want) {
		t.Fatalf("got %v want %v", got, want)
	}
}

func TestStateStackScratchAndDepthBoundary(t *testing.T) {
	for _, depth := range []int{0, 1, 4, 8, 16, 17, 32, maxDepth - 1, maxDepth} {
		t.Run(fmt.Sprint(depth), func(t *testing.T) {
			// Empty frames do not consume depth. Nonempty frames are
			// supplied leaf first, including both unresolved and located.
			frames := make([]trace.StackFrame, 0, depth+2)
			frames = append(frames, trace.StackFrame{})
			for i := 0; i < depth; i++ {
				frames = append(frames, trace.StackFrame{PC: uint64(i + 1), Func: fmt.Sprintf("frame%d", i), File: "fixture.go", Line: uint64(i + 1)})
			}
			frames = append(frames, trace.StackFrame{})
			e, err := trace.MakeEvent(trace.EventConfig[trace.StateTransition]{
				Kind: trace.EventStateTransition, Time: 1, Goroutine: 7, Stack: trace.MakeStack(frames),
				Details: trace.MakeGoStateTransition(7, trace.GoRunning, trace.GoSyscall),
			})
			if err != nil {
				t.Fatal(err)
			}
			c := newConverter(options{syscalls: true, sourceLines: true})
			err = c.accept(e)
			if len(c.frameScratch) != 0 {
				t.Fatal("scratch retains reader-owned stack frames")
			}
			for _, frame := range c.frameScratch[:cap(c.frameScratch)] {
				if frame != (trace.StackFrame{}) {
					t.Fatalf("scratch retains an old frame: %+v", frame)
				}
			}
			if depth == maxDepth {
				if err == nil || !strings.Contains(err.Error(), "span depth exceeds 1024") || c.events.len() != 0 || c.starts != 0 || len(c.pending) != 0 {
					t.Fatalf("over-limit mutation: err=%v events=%d starts=%d pending=%v", err, c.events.len(), c.starts, c.pending)
				}
				return
			}
			if err != nil {
				t.Fatal(err)
			}
			data, diag := render(t, c, transition(t, 3, 7, 7, trace.GoSyscall, trace.GoRunning))
			var out struct {
				Events []decodedStateEvent `json:"traceEvents"`
			}
			if err := json.Unmarshal(data, &out); err != nil {
				t.Fatal(err)
			}
			var starts []decodedStateEvent
			for _, ev := range out.Events {
				if ev.Phase == "B" {
					starts = append(starts, ev)
				}
			}
			if len(starts) != depth+1 || starts[0].Name != "Go syscall" {
				t.Fatalf("unexpected stack depth %d, diag %q", len(starts), diag)
			}
			for i, ev := range starts[1:] {
				want := depth - 1 - i
				if ev.Name != fmt.Sprintf("frame%d", want) || ev.Args.(map[string]any)["ev_profiler_source_line"] != float64(want+1) {
					t.Fatalf("frame %d: %v", i, ev)
				}
			}
		})
	}
}

func TestStateStackScratchClearsAfterReuseAndEmitFailure(t *testing.T) {
	c := newConverter(options{syscalls: true, sourceLines: true})
	for i := 0; i < 2; i++ {
		enter := transition(t, trace.Time(1+2*i), 7, 7, trace.GoRunning, trace.GoSyscall, "leaf", "parent")
		if err := c.accept(enter); err != nil {
			t.Fatal(err)
		}
		if err := c.accept(transition(t, trace.Time(2+2*i), 7, 7, trace.GoSyscall, trace.GoRunning)); err != nil {
			t.Fatal(err)
		}
	}
	// The buffer allocated by the first stack serves the second, and must
	// not retain frames even when the writer fails its budget check.
	if cap(c.frameScratch) < 2 || len(c.frameScratch) != 0 {
		t.Fatal("missing reusable scratch")
	}
	c.remaining = 1
	if err := c.accept(transition(t, 5, 7, 7, trace.GoRunning, trace.GoSyscall, "failed", "parent")); err == nil {
		t.Fatal("accepted over-budget event")
	}
	for _, frame := range c.frameScratch[:cap(c.frameScratch)] {
		if frame != (trace.StackFrame{}) {
			t.Fatal("scratch retained frame after error")
		}
	}
}

package main

import (
	"bytes"
	"encoding/json"
	"io"
	"os"
	"strings"
	"testing"

	"golang.org/x/exp/trace"
)

func runnableEntry(t *testing.T, at trace.Time, actor, target trace.GoID, from trace.GoState, reason string, frames ...trace.StackFrame) trace.Event {
	t.Helper()
	st := trace.MakeGoStateTransition(target, from, trace.GoRunnable)
	st.Reason = reason
	e, err := trace.MakeEvent(trace.EventConfig[trace.StateTransition]{
		Kind: trace.EventStateTransition, Time: at, Goroutine: actor,
		Stack: trace.MakeStack(frames), Details: st,
	})
	if err != nil {
		t.Fatal(err)
	}
	return e
}

func TestRunnableCreationYieldWakeAndSyscallReturn(t *testing.T) {
	const waiting, ready, running, sys = trace.GoWaiting, trace.GoRunnable, trace.GoRunning, trace.GoSyscall
	events := []trace.Event{
		transition(t, 1, trace.NoGoroutine, 6, trace.GoUndetermined, ready),
		transition(t, 3, trace.NoGoroutine, 6, ready, running),
		transition(t, 5, 1, 7, trace.GoNotExist, ready, "main.spawn"),
		transition(t, 7, trace.NoGoroutine, 7, ready, ready),
		transition(t, 10, trace.NoGoroutine, 7, ready, running),
		region(t, trace.EventRegionBegin, 7, 2, 12, 0, "owned"),
		block(t, 20, 7, "chan receive", trace.StackFrame{PC: 1, Func: "main.wait"}),
		transition(t, 30, 1, 7, waiting, ready, "main.signal"),
		transition(t, 35, trace.NoGoroutine, 7, ready, running),
		runnableEntry(t, 40, 7, 7, running, "runtime.Gosched", trace.StackFrame{PC: 2, Func: "main.yield", File: "owned.go", Line: 9}),
		transition(t, 45, trace.NoGoroutine, 7, ready, running),
		transition(t, 50, 7, 7, running, sys, "syscall.Read"),
		transition(t, 60, 7, 7, sys, ready),
		transition(t, 70, trace.NoGoroutine, 7, ready, running),
		region(t, trace.EventRegionEnd, 7, 2, 80, 0, "owned"),
		transition(t, 90, 1, 8, trace.GoNotExist, ready, "main.lingering"),
	}
	opts := options{runnable: true, blocks: true, syscalls: true, sourceLines: true}
	data, diag := render(t, newConverter(opts), events...)
	if !strings.Contains(diag, "runnable (unmatched entries=1, unmatched exits=1, complete without stack=1)") {
		t.Fatalf("diagnostics %q", diag)
	}
	checkStacks(t, data, map[string]int{
		"main.spawn > Go runnable: create":                  5,
		"main.wait > Go block: chan receive > owned":        10,
		"main.signal > Go wake-to-run > owned":              5,
		"main.yield > Go runnable: runtime.Gosched > owned": 5,
		"syscall.Read > Go syscall > owned":                 10,
		"Go runnable: syscall return > owned":               10,
		"owned":                                             28,
	})
	// -runnable includes wakes and must not duplicate them if both flags
	// are supplied.
	opts.wakes = true
	again, againDiag := render(t, newConverter(opts), events...)
	if !bytes.Equal(again, data) || againDiag != diag {
		t.Fatal("redundant wakes option changed output")
	}
	// Source evidence for the new category is retained in the exported
	// Chrome event. Ordinary EV Profiler source-site recognition is a
	// separate importer change tracked in issue #253.
	var wire struct {
		Events []struct {
			Ph, Cat, Name string
			Args          struct {
				File string `json:"ev_profiler_source_file"`
				Line uint32 `json:"ev_profiler_source_line"`
			}
		} `json:"traceEvents"`
	}
	if err := json.Unmarshal(data, &wire); err != nil {
		t.Fatal(err)
	}
	found := false
	for _, e := range wire.Events {
		if e.Ph == "B" && e.Cat == "go.runnable" && e.Name == "main.yield" {
			found = e.Args.File == "owned.go" && e.Args.Line == 9
		}
	}
	if !found {
		t.Fatal("missing raw recorded runnable site")
	}
}

func TestRunnableWithUnmatchedSyscallExit(t *testing.T) {
	const sys, ready, running = trace.GoSyscall, trace.GoRunnable, trace.GoRunning
	events := []trace.Event{
		transition(t, 1, trace.NoGoroutine, 7, trace.GoUndetermined, sys),
		transition(t, 10, 7, 7, sys, ready),
		transition(t, 20, trace.NoGoroutine, 7, ready, running),
	}
	data, diag := render(t, newConverter(options{runnable: true, syscalls: true}), events...)
	if !strings.Contains(diag, "syscalls (unmatched entries=0, unmatched exits=1, complete without stack=0)") {
		t.Fatalf("diagnostics %q", diag)
	}
	checkStacks(t, data, map[string]int{"Go runnable: syscall return": 10})
}

func TestRunnableAloneOnlyObservedEntries(t *testing.T) {
	const waiting, ready, running, sys = trace.GoWaiting, trace.GoRunnable, trace.GoRunning, trace.GoSyscall
	data, diag := render(t, newConverter(options{runnable: true}),
		transition(t, 1, trace.NoGoroutine, 7, trace.GoUndetermined, sys),
		transition(t, 2, 7, 7, sys, running),
		runnableEntry(t, 3, 7, 7, running, "preempted", trace.StackFrame{PC: 1, Func: "main.work"}),
		transition(t, 4, trace.NoGoroutine, 7, ready, ready),
		transition(t, 5, trace.NoGoroutine, 7, ready, running),
		transition(t, 6, 7, 7, running, sys, "syscall.Read"),
		transition(t, 7, 7, 7, sys, running),
		transition(t, 10, 1, 8, trace.GoNotExist, waiting),
		transition(t, 20, 1, 8, waiting, ready, "main.signal"),
		transition(t, 23, trace.NoGoroutine, 8, ready, running),
	)
	if diag != "" {
		t.Fatalf("unexpected diagnostics %q", diag)
	}
	// Direct syscall -> Running and created-blocked do not fabricate
	// runnable starts. The later real wake is still retained.
	checkStacks(t, data, map[string]int{
		"main.work > Go runnable: preempted": 2,
		"main.signal > Go wake-to-run":       3,
	})
}

func BenchmarkSavedRunnable(b *testing.B) {
	paths := []struct{ name, path string }{{"short", "testdata/runnable/runnable.trace"}}
	if p := os.Getenv("EV_GO_RUNNABLE_TRACE"); p != "" {
		paths = append(paths, struct{ name, path string }{"dense", p})
	}
	for _, fixture := range paths {
		raw, err := os.ReadFile(fixture.path)
		if err != nil {
			b.Fatal(err)
		}
		for _, source := range []bool{false, true} {
			name := "plain"
			if source {
				name = "source"
			}
			b.Run(fixture.name+"/"+name, func(b *testing.B) {
				b.ReportAllocs()
				b.SetBytes(int64(len(raw)))
				for b.Loop() {
					if err := convert(bytes.NewReader(raw), io.Discard, io.Discard, options{runnable: true, sourceLines: source}); err != nil {
						b.Fatal(err)
					}
				}
			})
		}
	}
}

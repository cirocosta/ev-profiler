package main

import (
	"encoding/json"
	"fmt"
	"slices"
	"strings"
	"testing"

	"golang.org/x/exp/trace"
)

func TestWakeToRun(t *testing.T) {
	const waiting, ready, run = trace.GoWaiting, trace.GoRunnable, trace.GoRunning
	const none = trace.NoGoroutine
	wake := func(at trace.Time, g trace.GoID) trace.Event {
		return transition(t, at, 1, g, waiting, ready, "runtime.send", "main.submit")
	}
	data, diag := render(t, newConverter(options{wakes: true}),
		transition(t, 1, none, 7, trace.GoUndetermined, waiting),
		wake(10, 7),
		wake(12, 8),
		transition(t, 13, none, 7, ready, ready),
		transition(t, 16, none, 8, ready, run),
		transition(t, 21, none, 9, waiting, ready),
		wake(23, 10),
		transition(t, 25, none, 7, ready, run),
		transition(t, 31, none, 9, ready, run),
		region(t, trace.EventRegionBegin, 7, 2, 40, 0, "consume"),
		region(t, trace.EventRegionEnd, 7, 2, 48, 0, "consume"),
	)
	if !strings.Contains(diag, "incomplete wakes=1, complete without stack=1") {
		t.Errorf("diagnostics %q", diag)
	}
	var stream struct {
		Events []struct {
			Ph, Name, Cat string
			Tid           trace.GoID
			Ts            json.Number
			Args          struct {
				Waker *trace.GoID `json:"waker_id"`
			}
		} `json:"traceEvents"`
	}
	if err := json.Unmarshal(data, &stream); err != nil {
		t.Fatal(err)
	}
	var starts []string
	for _, e := range stream.Events {
		if e.Ph != "B" || e.Cat != "go.wake" {
			continue
		}
		if e.Tid == 10 {
			t.Fatal("kept an incomplete wake")
		}
		if e.Name == "Go wake-to-run" {
			waker := none
			if e.Args.Waker != nil {
				waker = *e.Args.Waker
			}
			starts = append(starts, fmt.Sprintf("%d %s %d", e.Tid, e.Ts, waker))
		}
	}
	if want := []string{"7 0.010 1", "8 0.012 1", "9 0.021 -1"}; !slices.Equal(starts, want) {
		t.Errorf("wake events %v, want %v", starts, want)
	}

	t.Run("intervals on targets", func(t *testing.T) {
		var result struct {
			Recording struct {
				Origin string `json:"origin_ns"`
				Tracks []struct{ Tid int }
			}
			Occurrences struct {
				Rows []struct {
					Track int
					Range [2]int `json:"range_ns"`
				}
			}
		}
		query(t, data, &result, "spans", "--track", "all", "--during", "Go wake-to-run")
		var got [][3]int
		for _, row := range result.Occurrences.Rows {
			g := result.Recording.Tracks[row.Track-1].Tid
			got = append(got, [3]int{g, row.Range[0], row.Range[1]})
		}
		want := [][3]int{{7, 0, 15}, {8, 2, 6}, {9, 11, 21}}
		if result.Recording.Origin != "10" || !slices.Equal(got, want) {
			t.Fatalf("origin %s, got %v, want %v", result.Recording.Origin, got, want)
		}
	})
	t.Run("waking stacks", func(t *testing.T) {
		checkStacks(t, data, map[string]int{
			"runtime.send > main.submit > Go wake-to-run": 15 + 4,
			"Go wake-to-run": 10,
			"consume":        8,
		})
	})
}

func TestOnlyWaitingToRunnableStartsAWake(t *testing.T) {
	const ready, run, sys = trace.GoRunnable, trace.GoRunning, trace.GoSyscall
	const none = trace.NoGoroutine
	events := []trace.Event{
		transition(t, 1, none, 4, trace.GoUndetermined, ready),
		transition(t, 2, none, 4, ready, run),
		transition(t, 3, 4, 7, trace.GoNotExist, ready, "spawn"),
		transition(t, 4, none, 7, ready, run),
		region(t, trace.EventRegionBegin, 7, 1, 5, 0, "work"),
		transition(t, 6, 7, 7, run, ready, "yield"),
		transition(t, 9, none, 7, ready, run),
		transition(t, 10, 7, 7, run, sys, "syscall.Read"),
		transition(t, 15, 7, 7, sys, ready),
		transition(t, 19, none, 7, ready, run),
		transition(t, 20, 7, 7, run, trace.GoWaiting),
		transition(t, 25, 4, 7, trace.GoWaiting, ready, "main.submit"),
		transition(t, 28, none, 7, ready, run),
		region(t, trace.EventRegionEnd, 7, 1, 30, 0, "work"),
	}
	for _, opts := range []options{{}, {syscalls: true}, {wakes: true}, {syscalls: true, wakes: true}} {
		t.Run(fmt.Sprintf("syscalls=%t,wakes=%t", opts.syscalls, opts.wakes), func(t *testing.T) {
			data, diag := render(t, newConverter(opts), events...)
			if diag != "" {
				t.Fatal(diag)
			}
			want := map[string]int{"work": 25}
			if opts.syscalls {
				want["syscall.Read > Go syscall > work"] = 5
				want["work"] -= 5
			}
			if opts.wakes {
				want["main.submit > Go wake-to-run > work"] = 3
				want["work"] -= 3
			}
			checkStacks(t, data, want)
		})
	}
}

func TestWakeWithoutUsableFrames(t *testing.T) {
	// trace writer wakes can have a single empty frame at PC zero.
	e, err := trace.MakeEvent(trace.EventConfig[trace.StateTransition]{
		Kind: trace.EventStateTransition, Time: 10, Goroutine: 7,
		Stack:   trace.MakeStack([]trace.StackFrame{{}}),
		Details: trace.MakeGoStateTransition(8, trace.GoWaiting, trace.GoRunnable),
	})
	if err != nil {
		t.Fatal(err)
	}
	data, diag := render(t, newConverter(options{wakes: true}), e,
		transition(t, 15, trace.NoGoroutine, 8, trace.GoRunnable, trace.GoRunning))
	if !strings.Contains(diag, "incomplete wakes=0, complete without stack=1") {
		t.Errorf("diagnostics %q", diag)
	}
	checkStacks(t, data, map[string]int{"Go wake-to-run": 5})
}

func TestWakeSourceSiteBelongsToWakerOnTargetTrack(t *testing.T) {
	const target, actor = trace.GoID(7), trace.GoID(1)
	start, err := trace.MakeEvent(trace.EventConfig[trace.StateTransition]{
		Kind: trace.EventStateTransition, Time: 10, Goroutine: actor,
		Stack:   trace.MakeStack([]trace.StackFrame{{PC: 1, Func: "main.signal", File: "wake\"🚀.go", Line: 6}}),
		Details: trace.MakeGoStateTransition(target, trace.GoWaiting, trace.GoRunnable),
	})
	if err != nil {
		t.Fatal(err)
	}
	data, diag := render(t, newConverter(options{wakes: true, sourceLines: true}),
		start, transition(t, 17, trace.NoGoroutine, target, trace.GoRunnable, trace.GoRunning))
	if diag != "" {
		t.Fatal(diag)
	}
	var result struct {
		Recording struct{ Tracks []struct{ Tid int } }
		Stacks    struct {
			Rows []struct {
				Own    int
				Frames []struct {
					Name, File string
					Line       uint32
					Origin     string `json:"source_line_origin"`
				}
			}
		}
	}
	query(t, data, &result, "stacks", "--track", "all", "--limit", "0")
	if len(result.Recording.Tracks) != 1 || result.Recording.Tracks[0].Tid != int(target) ||
		len(result.Stacks.Rows) != 1 || result.Stacks.Rows[0].Own != 7 {
		t.Fatalf("unexpected result %+v", result)
	}
	frames := result.Stacks.Rows[0].Frames
	if len(frames) != 2 || frames[0].Name != "main.signal" || frames[0].File != "wake\"🚀.go" ||
		frames[0].Line != 6 || frames[0].Origin != "observed" || frames[1].Name != "Go wake-to-run" {
		t.Fatalf("unexpected frames %+v", frames)
	}
}

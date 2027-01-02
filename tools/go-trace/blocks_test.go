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

func block(t *testing.T, at trace.Time, g trace.GoID, reason string, frames ...trace.StackFrame) trace.Event {
	t.Helper()
	st := trace.MakeGoStateTransition(g, trace.GoRunning, trace.GoWaiting)
	st.Reason = reason
	e, err := trace.MakeEvent(trace.EventConfig[trace.StateTransition]{
		Kind: trace.EventStateTransition, Time: at, Goroutine: g,
		Stack: trace.MakeStack(frames), Details: st,
	})
	if err != nil {
		t.Fatal(err)
	}
	return e
}

func TestBlockedIntervalThenWakeOnSameTarget(t *testing.T) {
	const waiting, ready, running = trace.GoWaiting, trace.GoRunnable, trace.GoRunning
	data, diag := render(t, newConverter(options{blocks: true, wakes: true, sourceLines: true}),
		transition(t, 1, trace.NoGoroutine, 6, trace.GoUndetermined, waiting),
		transition(t, 5, 1, 6, waiting, ready, "main.releasePrior"),
		transition(t, 8, trace.NoGoroutine, 6, ready, running),
		region(t, trace.EventRegionBegin, 7, 2, 10, 0, "owned"),
		block(t, 20, 7, "chan receive", trace.StackFrame{PC: 1, Func: "main.wait", File: "owned.go", Line: 9}),
		transition(t, 25, trace.NoGoroutine, 7, waiting, waiting),
		transition(t, 30, 1, 7, waiting, ready, "main.signal"),
		transition(t, 35, trace.NoGoroutine, 7, ready, running),
		region(t, trace.EventRegionEnd, 7, 2, 60, 0, "owned"),
		block(t, 61, 8, "sync"),
		transition(t, 65, 1, 8, waiting, ready, "main.unlock"),
		transition(t, 67, trace.NoGoroutine, 8, ready, running),
		block(t, 70, 9, "select", trace.StackFrame{PC: 2, Func: "main.lingering"}),
	)
	if !strings.Contains(diag, "blocks (unmatched entries=1, unmatched exits=1, complete without stack=1)") {
		t.Fatalf("diagnostics %q", diag)
	}
	checkStacks(t, data, map[string]int{
		"main.releasePrior > Go wake-to-run":         3,
		"main.wait > Go block: chan receive > owned": 10,
		"main.signal > Go wake-to-run > owned":       5,
		"owned":                                      35,
		"Go block: sync":                             4,
		"main.unlock > Go wake-to-run":               2,
	})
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
	query(t, data, &result, "spans", "--track", "all", "--during", "Go block: chan receive")
	if result.Recording.Origin != "5" || len(result.Occurrences.Rows) != 1 ||
		result.Occurrences.Rows[0].Range != [2]int{15, 25} ||
		result.Recording.Tracks[result.Occurrences.Rows[0].Track-1].Tid != 7 {
		t.Fatalf("unexpected block occurrence %+v", result)
	}

	// The source location belongs to the blocked target's stack.
	var sites struct {
		Stacks struct {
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
	query(t, data, &sites, "stacks", "--track", "all", "--limit", "0")
	found := false
	for _, row := range sites.Stacks.Rows {
		f := row.Frames[0]
		if f.Name == "main.wait" {
			found = row.Own == 10 && f.File == "owned.go" && f.Line == 9 && f.Origin == "observed"
		}
	}
	if !found {
		t.Fatalf("missing recorded blocked site %+v", sites)
	}
}

func TestBlocksAloneDoNotRecordWakesOrCreateBlocked(t *testing.T) {
	const waiting, ready, running = trace.GoWaiting, trace.GoRunnable, trace.GoRunning
	data, diag := render(t, newConverter(options{blocks: true}),
		transition(t, 1, 1, 6, trace.GoNotExist, waiting, "main.createdBlocked"),
		transition(t, 5, 1, 6, waiting, ready),
		block(t, 10, 7, "", trace.StackFrame{PC: 1, Func: "main.wait"}),
		transition(t, 20, 1, 7, waiting, ready, "main.signal"),
		transition(t, 30, trace.NoGoroutine, 7, ready, running),
	)
	if !strings.Contains(diag, "unmatched exits=1") {
		t.Fatalf("diagnostics %s", diag)
	}
	checkStacks(t, data, map[string]int{"main.wait > Go block": 10})
	var output struct {
		Events []struct{ Name, Cat string } `json:"traceEvents"`
	}
	if err := json.Unmarshal(data, &output); err != nil {
		t.Fatal(err)
	}
	for _, e := range output.Events {
		if e.Cat == "go.wake" || e.Name == "main.createdBlocked" {
			t.Fatalf("unexpected event %+v", e)
		}
	}
}

func BenchmarkSavedBlocks(b *testing.B) {
	paths := []struct{ name, path string }{{"short", "testdata/blocks/blocks.trace"}}
	if p := os.Getenv("EV_GO_BLOCK_TRACE"); p != "" {
		paths = append(paths, struct{ name, path string }{"dense", p})
	}
	for _, fixture := range paths {
		raw, err := os.ReadFile(fixture.path)
		if err != nil {
			b.Fatal(err)
		}
		b.Run(fixture.name, func(b *testing.B) {
			b.ReportAllocs()
			b.SetBytes(int64(len(raw)))
			for b.Loop() {
				if err := convert(bytes.NewReader(raw), io.Discard, io.Discard, options{blocks: true}); err != nil {
					b.Fatal(err)
				}
			}
		})
	}
}

func TestBlockNamePreservesReason(t *testing.T) {
	for _, reason := range []string{"chan receive", "chan send", "sync", "select", "sleep", "network", "sync.(*Cond).Wait", "unknown\" reason"} {
		if got, want := blockName(reason), "Go block: "+reason; got != want {
			t.Fatalf("reason %q: got %q want %q", reason, got, want)
		}
	}
}

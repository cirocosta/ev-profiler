package main

import (
	"bytes"
	"context"
	"encoding/json"
	"fmt"
	"io"
	"os"
	"os/exec"
	runtimeTrace "runtime/trace"
	"slices"
	"strings"
	"sync"
	"testing"
	"time"

	"golang.org/x/exp/trace"
)

func region(t *testing.T, kind trace.EventKind, g trace.GoID, thread trace.ThreadID, at trace.Time, task trace.TaskID, name string) trace.Event {
	t.Helper()
	e, err := trace.MakeEvent(trace.EventConfig[trace.Region]{
		Kind: kind, Goroutine: g, Thread: thread, Time: at,
		Details: trace.Region{Type: name, Task: task},
	})
	if err != nil {
		t.Fatal(err)
	}
	return e
}

func TestTypedEventArgumentsPreserveShape(t *testing.T) {
	for _, test := range []struct {
		name string
		args any
		want string
	}{
		{"thread", threadNameArgs{Name: "Goroutine"}, `{"ph":"B","pid":1,"tid":7,"args":{"name":"Goroutine"}}`},
		{"zero task", regionArgs{TaskID: 0}, `{"ph":"B","pid":1,"tid":7,"args":{"task_id":0}}`},
		{"zero waker", wakeArgs{WakerID: 0}, `{"ph":"B","pid":1,"tid":7,"args":{"waker_id":0}}`},
		{"absent", nil, `{"ph":"B","pid":1,"tid":7}`},
	} {
		t.Run(test.name, func(t *testing.T) {
			got, err := json.Marshal(event{Phase: "B", PID: 1, G: 7, Args: test.args})
			if err != nil || string(got) != test.want {
				t.Fatalf("got %s, err %v; want %s", got, err, test.want)
			}
		})
	}
}

func TestTimestampMatchesDecimalReference(t *testing.T) {
	values := []trace.Time{0, 1, 9, 10, 99, 100, 999, 1000, 1001, 9_007_199_254_740_993, 1<<63 - 1}
	var n uint64 = 1
	for range 10000 {
		n = n*6364136223846793005 + 1
		values = append(values, trace.Time(n&((1<<63)-1)))
	}
	for _, at := range values {
		want := fmt.Sprintf("%d.%03d", at/1000, at%1000)
		formatted := timestamp(at)
		if got := string(formatted.text[:formatted.n]); got != want {
			t.Fatalf("timestamp(%d) = %q, want %q", at, got, want)
		}
	}
}

func TestNegativeTimestampRejectsBeforeEventEncoding(t *testing.T) {
	for _, tc := range []struct {
		name  string
		opts  options
		event trace.Event
	}{
		{"region", options{}, region(t, trace.EventRegionBegin, 7, 1, -1, 0, "bad")},
		{"syscall", options{syscalls: true}, transition(t, -1, 7, 7, trace.GoRunning, trace.GoSyscall, "bad")},
		{"wake", options{wakes: true}, transition(t, -1, 1, 7, trace.GoWaiting, trace.GoRunnable, "bad")},
	} {
		t.Run(tc.name, func(t *testing.T) {
			c := newConverter(tc.opts)
			if err := c.accept(tc.event); err == nil || c.events.len() != 0 || len(c.pending) != 0 || len(c.open) != 0 {
				t.Fatalf("negative timestamp: err=%v events=%d pending=%v open=%v", err, c.events.len(), c.pending, c.open)
			}
		})
	}
}

func TestRegionBoundaries(t *testing.T) {
	const start = 9_007_199_254_740_993
	const begin, end = trace.EventRegionBegin, trace.EventRegionEnd
	c := newConverter(options{})
	for _, event := range []trace.Event{
		region(t, end, 7, 1, start-1, 9, "before"),
		region(t, begin, 7, 1, start, 1, "work"),
		region(t, begin, 8, 1, start+1, 1, "cut"),
		region(t, begin, 7, 2, start+2, 2, "work"),
		region(t, begin, 8, 3, start+3, 1, "other"),
		region(t, end, 7, 4, start+4, 2, "work"),
		region(t, end, 8, 3, start+5, 1, "other"),
		region(t, end, 7, 2, start+6, 1, "work"),
	} {
		if err := c.accept(event); err != nil {
			t.Fatal(err)
		}
	}
	var out, diag bytes.Buffer
	if err := c.finish(&out, &diag); err != nil {
		t.Fatal(err)
	}
	if !strings.Contains(diag.String(), "unmatched begins=1, unmatched ends=1") {
		t.Fatal(diag.String())
	}
	var got struct {
		Events []struct {
			Ph, Name string
			Tid      int
			Ts       json.Number
			Args     struct {
				Task int `json:"task_id"`
			}
		} `json:"traceEvents"`
	}
	if err := json.Unmarshal(out.Bytes(), &got); err != nil {
		t.Fatal(err)
	}
	var edges []string
	for _, e := range got.Events {
		if e.Ph != "M" {
			edges = append(edges, fmt.Sprintf("%s %d %s %q %d", e.Ph, e.Tid, e.Ts, e.Name, e.Args.Task))
		}
	}
	want := []string{
		`B 7 9007199254740.993 "work" 1`,
		`B 7 9007199254740.995 "work" 2`,
		`B 8 9007199254740.996 "other" 1`,
		`E 7 9007199254740.997 "" 0`,
		`E 8 9007199254740.998 "" 0`,
		`E 7 9007199254740.999 "" 0`,
	}
	if !slices.Equal(edges, want) {
		t.Fatalf("got %q, want %q", edges, want)
	}
	t.Run("nested work in CLI", func(t *testing.T) {
		var result struct {
			Recording struct {
				Origin string `json:"origin_ns"`
				Tracks []struct{ Tid int }
			}
			Stacks struct {
				Rows []struct {
					Own    int
					Frames []struct{ Name string }
				}
			}
		}
		query(t, out.Bytes(), &result, "stacks", "--track", "1", "--during", "work")
		rec := result.Recording
		if rec.Origin != "9007199254740993" || len(rec.Tracks) != 2 || rec.Tracks[0].Tid != 7 || rec.Tracks[1].Tid != 8 {
			t.Fatalf("unexpected clock or goroutines: %+v", rec)
		}
		// spans counts the outer occurrence. stacks must keep both levels.
		for _, row := range result.Stacks.Rows {
			if len(row.Frames) == 2 && row.Frames[0].Name == "work" && row.Frames[1].Name == "work" && row.Own == 2 {
				return
			}
		}
		t.Fatalf("missing nested work: %+v", result.Stacks)
	})
}

func TestIncompleteAndMismatchedRegions(t *testing.T) {
	c := newConverter(options{})
	if err := c.accept(region(t, trace.EventRegionBegin, 7, 1, 10, 3, "open")); err != nil {
		t.Fatal(err)
	}
	if err := c.accept(region(t, trace.EventRegionEnd, 7, 1, 20, 4, "open")); err == nil {
		t.Fatal("accepted an end for a different task")
	}
	var out, diag bytes.Buffer
	if err := c.finish(&out, &diag); err == nil || out.Len() != 0 || !strings.Contains(diag.String(), "unmatched begins=1") {
		t.Fatalf("error %v, output %q, diagnostics %q", err, &out, &diag)
	}
}

func TestRegionLimits(t *testing.T) {
	first := region(t, trace.EventRegionBegin, 7, 1, 1, 0, "work")
	for name, setup := range map[string]func(*converter){
		"bytes": func(c *converter) { c.remaining = 1 },
		"spans": func(c *converter) { c.starts = maxSpans },
		"depth": func(c *converter) { c.open[7] = make([]openRegion, maxDepth) },
		"tracks": func(c *converter) {
			for i := range maxTracks {
				c.open[trace.GoID(i+10)] = nil
			}
		},
	} {
		t.Run(name, func(t *testing.T) {
			c := newConverter(options{})
			setup(c)
			if err := c.accept(first); err == nil {
				t.Fatal("accepted an over-limit region")
			}
		})
	}
}

func capture(t *testing.T) []byte {
	t.Helper()
	var raw bytes.Buffer
	if err := runtimeTrace.Start(&raw); err != nil {
		t.Fatal(err)
	}
	ctx := context.Background()
	for range 2 {
		runtimeTrace.WithRegion(ctx, "work", func() {
			runtimeTrace.WithRegion(ctx, "wait", func() {})
		})
	}
	runtimeTrace.Stop()
	return raw.Bytes()
}

func TestFlightRecorderSnapshotRetainsCompleteRegions(t *testing.T) {
	var first, second bytes.Buffer
	func() {
		fr := runtimeTrace.NewFlightRecorder(runtimeTrace.FlightRecorderConfig{
			MinAge: time.Minute, MaxBytes: 4 << 20,
		})
		if err := fr.Start(); err != nil {
			t.Fatal(err)
		}
		defer fr.Stop()
		ctx := context.Background()
		outer := runtimeTrace.StartRegion(ctx, "flight-outer")
		runtimeTrace.WithRegion(ctx, "flight-child", func() {})
		_, err := fr.WriteTo(&first)
		outer.End()
		if err != nil {
			t.Fatal(err)
		}
		runtimeTrace.WithRegion(ctx, "flight-later", func() {})
		if _, err := fr.WriteTo(&second); err != nil {
			t.Fatal(err)
		}
	}()

	for _, test := range []struct {
		name       string
		raw        []byte
		names      []string
		incomplete bool
	}{
		{"open parent", first.Bytes(), []string{"flight-child"}, true},
		{"completed parent", second.Bytes(), []string{"flight-child", "flight-later", "flight-outer"}, false},
	} {
		t.Run(test.name, func(t *testing.T) {
			var out, diag bytes.Buffer
			if err := convert(bytes.NewReader(test.raw), &out, &diag, options{}); err != nil {
				t.Fatal(err)
			}
			if test.incomplete {
				if !strings.Contains(diag.String(), "skipped incomplete regions (unmatched begins=1, unmatched ends=0)") {
					t.Fatalf("missing incomplete-parent diagnostic: %s", diag.String())
				}
			} else if strings.Contains(diag.String(), "skipped incomplete regions") {
				t.Fatalf("completed snapshot has an incomplete-region diagnostic: %s", diag.String())
			}
			var raw struct {
				Events []struct{ Ph, Name string } `json:"traceEvents"`
			}
			if err := json.Unmarshal(out.Bytes(), &raw); err != nil {
				t.Fatal(err)
			}
			var names []string
			for _, e := range raw.Events {
				if e.Ph == "B" {
					names = append(names, e.Name)
				}
			}
			slices.Sort(names)
			if !slices.Equal(names, test.names) {
				t.Fatalf("got %v, want %v", names, test.names)
			}
			// The Rust importer must see only the complete regions as well.
			var answer struct {
				Spans struct {
					Names []struct {
						Name        string
						Occurrences int
					}
				}
			}
			query(t, out.Bytes(), &answer, "spans")
			names = names[:0]
			for _, span := range answer.Spans.Names {
				if span.Occurrences != 1 {
					t.Fatalf("unexpected occurrence count: %+v", span)
				}
				names = append(names, span.Name)
			}
			slices.Sort(names)
			if !slices.Equal(names, test.names) {
				t.Fatalf("imported %v, want %v", names, test.names)
			}
		})
	}
}

// Generate an actual Go trace once, outside the timer. This exercises the
// parser and converter, not just JSON encoding of an invented event array.
func BenchmarkConvertRegions(b *testing.B) {
	for _, count := range []int{100, 100000} {
		b.Run(fmt.Sprint(count), func(b *testing.B) {
			var raw bytes.Buffer
			if err := runtimeTrace.Start(&raw); err != nil {
				b.Fatal(err)
			}
			ctx := context.Background()
			var wg sync.WaitGroup
			for range 4 {
				wg.Add(1)
				go func() {
					defer wg.Done()
					for range count / 4 {
						runtimeTrace.WithRegion(ctx, "compute", func() {})
					}
				}()
			}
			wg.Wait()
			runtimeTrace.Stop()
			b.ReportAllocs()
			b.SetBytes(int64(raw.Len()))
			for b.Loop() {
				if err := convert(bytes.NewReader(raw.Bytes()), io.Discard, io.Discard, options{}); err != nil {
					b.Fatal(err)
				}
			}
		})
	}
}

func TestBadTraceHasNoOutput(t *testing.T) {
	raw := capture(t)
	for name, data := range map[string][]byte{
		"invalid":  []byte("no header"),
		"cut":      raw[:len(raw)/2],
		"trailing": append(raw, 0xff),
	} {
		t.Run(name, func(t *testing.T) {
			var out, diag bytes.Buffer
			if err := convert(bytes.NewReader(data), &out, &diag, options{}); err == nil || out.Len() != 0 {
				t.Fatalf("error %v, wrote %d bytes", err, out.Len())
			}
		})
	}
}

func query(t *testing.T, input []byte, result any, args ...string) {
	t.Helper()
	bin := os.Getenv("EV_PROFILER")
	if bin == "" {
		t.Skip("set EV_PROFILER to the absolute path of the CLI")
	}
	cmd := exec.Command(bin, append(args, "-", "--json")...)
	cmd.Stdin = bytes.NewReader(input)
	out, err := cmd.CombinedOutput()
	if err != nil {
		t.Fatalf("%v: %v\n%s", args, err, out)
	}
	if err := json.Unmarshal(out, result); err != nil {
		t.Fatalf("%v: %v\n%s", args, err, out)
	}
}

func TestRegionQueries(t *testing.T) {
	var out, diag bytes.Buffer
	if err := convert(bytes.NewReader(capture(t)), &out, &diag, options{}); err != nil {
		t.Fatal(err)
	}
	if diag.Len() != 0 {
		t.Fatal(diag.String())
	}
	var result struct {
		Occurrences struct {
			Rows []struct {
				Range [2]int64 `json:"range_ns"`
			}
		}
	}
	windows := func(name string, flags ...string) [][2]int64 {
		t.Helper()
		query(t, out.Bytes(), &result, append([]string{"spans", "--during", name}, flags...)...)
		var ranges [][2]int64
		for _, row := range result.Occurrences.Rows {
			ranges = append(ranges, row.Range)
		}
		return ranges
	}
	work, wait := windows("work"), windows("wait")
	if len(work) != 2 || len(wait) != 2 {
		t.Fatalf("work %v, wait %v", work, wait)
	}
	for i, w := range wait {
		if w[0] < work[i][0] || w[1] > work[i][1] || w[0] >= w[1] {
			t.Fatalf("wait %v outside work %v", w, work[i])
		}
	}
	slow := windows("wait", "--slowest", "1")
	if len(slow) != 1 || slow[0][1]-slow[0][0] != max(wait[0][1]-wait[0][0], wait[1][1]-wait[1][0]) {
		t.Fatalf("slowest %v, waits %v", slow, wait)
	}
}

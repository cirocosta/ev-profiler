package main

import (
	"bytes"
	"context"
	"encoding/json"
	"fmt"
	"io"
	runtimeTrace "runtime/trace"
	"slices"
	"strings"
	"testing"

	"golang.org/x/exp/trace"
)

func selectedLogs(t *testing.T, names ...string) logPoints {
	t.Helper()
	var points logPoints
	for _, name := range names {
		if err := points.Set(name); err != nil {
			t.Fatal(err)
		}
	}
	return points
}

func logEvent(t *testing.T, g trace.GoID, at trace.Time, task trace.TaskID, cat, msg string) trace.Event {
	t.Helper()
	e, err := trace.MakeEvent(trace.EventConfig[trace.Log]{
		Kind: trace.EventLog, Goroutine: g, Thread: 1, Time: at,
		Details: trace.Log{Task: task, Category: cat, Message: msg},
	})
	if err != nil {
		t.Fatal(err)
	}
	return e
}

func TestLogSelectorsAreExactAndBounded(t *testing.T) {
	var points logPoints
	for _, invalid := range []string{"", "phase", "=sent", "phase=", "phase=\xff", "x=" + strings.Repeat("a", maxLogSelectorBytes-1)} {
		if err := points.Set(invalid); err == nil || len(points) != 0 {
			t.Fatalf("accepted invalid selector %q", invalid)
		}
	}
	if err := points.Set("phase=sent=again"); err != nil {
		t.Fatal(err)
	}
	if points[logKey{"phase", "sent=again"}] != "phase=sent=again" || points[logKey{"phase", "sent"}] != "" {
		t.Fatal("selector changed or accepted a prefix")
	}
	if err := points.Set("phase=sent=again"); err == nil || len(points) != 1 {
		t.Fatal("accepted duplicate selector")
	}
	if err := points.Set("x=" + strings.Repeat("a", maxLogSelectorBytes-2)); err != nil {
		t.Fatal("exact byte limit rejected:", err)
	}
	for i := len(points); i < maxLogSelectors; i++ {
		if err := points.Set(fmt.Sprintf("k=%d", i)); err != nil {
			t.Fatal(err)
		}
	}
	if err := points.Set("k=too-many"); err == nil || len(points) != maxLogSelectors {
		t.Fatal("selector count not bounded")
	}
}

type logJSON struct {
	Ph, Name, Cat string
	Scope         string `json:"s"`
	Tid           trace.GoID
	Ts            json.Number
	Args          struct {
		Task trace.TaskID `json:"task_id"`
	}
}

func logJSONEvents(t *testing.T, raw []byte) []logJSON {
	t.Helper()
	var decoded struct {
		Events []logJSON `json:"traceEvents"`
	}
	if err := json.Unmarshal(raw, &decoded); err != nil {
		t.Fatal(err)
	}
	return decoded.Events
}

func TestLogPointsRetainRawIdentityWithoutIntervals(t *testing.T) {
	points := selectedLogs(t, "phase=sent", "phase=reply", "escaped=é<&")
	c := newConverter(options{logPoints: points})
	for _, e := range []trace.Event{
		region(t, trace.EventRegionBegin, 7, 1, 10, 1, "incomplete"),
		logEvent(t, 7, 11, 0, "phase", "sent"),
		logEvent(t, 8, 12, ^trace.TaskID(0), "phase", "reply"),
		logEvent(t, 8, 13, 2, "phase", "not selected"),
		logEvent(t, 8, 14, 3, "unrequested", "private"),
		logEvent(t, 8, 9_007_199_254_740_993, 2, "escaped", "é<&"),
	} {
		if err := c.accept(e); err != nil {
			t.Fatal(err)
		}
	}
	var out, diag bytes.Buffer
	if err := c.finish(&out, &diag); err != nil {
		t.Fatal(err)
	}
	if !strings.Contains(diag.String(), "unmatched begins=1") || c.starts != 1 || c.marks != 3 {
		t.Fatalf("incorrect independent counters: %d/%d %s", c.starts, c.marks, &diag)
	}
	var got []string
	for _, e := range logJSONEvents(t, out.Bytes()) {
		if e.Ph != "M" {
			got = append(got, fmt.Sprintf("%s %s %s %d %s %d %q", e.Ph, e.Scope, e.Cat, e.Tid, e.Ts, e.Args.Task, e.Name))
		}
	}
	want := []string{
		`i t go.log 7 0.011 0 "phase=sent"`,
		`i t go.log 8 0.012 18446744073709551615 "phase=reply"`,
		`i t go.log 8 9007199254740.993 2 "escaped=é<&"`,
	}
	if !slices.Equal(got, want) {
		t.Fatalf("got %q want %q", got, want)
	}
	if bytes.Contains(out.Bytes(), []byte("private")) || bytes.Contains(out.Bytes(), []byte("not selected")) {
		t.Fatal("unrequested log escaped")
	}
	t.Run("marks are not elapsed samples", func(t *testing.T) {
		var result struct {
			Recording struct {
				Tracks []struct{ Marks, Weight, Samples int }
			}
		}
		query(t, out.Bytes(), &result, "spans")
		var marks int
		for _, tr := range result.Recording.Tracks {
			marks += tr.Marks
			if tr.Weight != 0 || tr.Samples != 0 {
				t.Fatalf("point converted into weight: %+v", tr)
			}
		}
		if marks != 3 {
			t.Fatalf("marks=%d", marks)
		}
	})
}

func TestLogPointsRefuseBoundsAndInvalidCoordinates(t *testing.T) {
	points := selectedLogs(t, "phase=sent")
	for _, tc := range []struct {
		name  string
		setup func(*converter)
		e     trace.Event
	}{
		{"bytes", func(c *converter) { c.remaining = 0 }, logEvent(t, 7, 10, 1, "phase", "sent")},
		{"combined", func(c *converter) { c.starts = maxSpans }, logEvent(t, 7, 10, 1, "phase", "sent")},
		{"negative-time", func(*converter) {}, logEvent(t, 7, -1, 1, "phase", "sent")},
		{"negative-goroutine", func(*converter) {}, logEvent(t, -1, 10, 1, "phase", "sent")},
		{"tracks", func(c *converter) {
			for i := range maxTracks {
				c.open[trace.GoID(i+10)] = nil
			}
		}, logEvent(t, 7, 10, 1, "phase", "sent")},
	} {
		t.Run(tc.name, func(t *testing.T) {
			c := newConverter(options{logPoints: points})
			tc.setup(c)
			if err := c.accept(tc.e); err == nil || c.marks != 0 || c.events.len() != 0 {
				t.Fatalf("accepted %s: marks=%d events=%d err=%v", tc.name, c.marks, c.events.len(), err)
			}
		})
	}
	c := newConverter(options{logPoints: points})
	c.starts, c.marks = maxSpans-1, 1
	if err := c.accept(region(t, trace.EventRegionBegin, 7, 1, 10, 1, "too much")); err == nil {
		t.Fatal("region bypassed combined bound")
	}
	// Unselected logs are not validated or retained.
	c = newConverter(options{logPoints: points})
	if err := c.accept(logEvent(t, -1, -1, 1, "other", "secret")); err != nil || c.events.len() != 0 {
		t.Fatal("unselected log affected result", err)
	}
	for _, pair := range []logKey{{"", "sent"}, {"phase", ""}, {"phase", strings.Repeat("x", 64<<10)}, {strings.Repeat("c", maxLogSelectorBytes), "sent"}} {
		if err := c.accept(logEvent(t, -1, -1, 1, pair.category, pair.message)); err != nil || c.events.len() != 0 {
			t.Fatal("impossible-to-match log affected result", err)
		}
	}
	var out, diag bytes.Buffer
	if err := c.finish(&out, &diag); err == nil || out.Len() != 0 {
		t.Fatal("empty selected input unexpectedly succeeded", err)
	}
}

func captureLogPoints(t *testing.T) []byte {
	t.Helper()
	var raw bytes.Buffer
	if err := runtimeTrace.Start(&raw); err != nil {
		t.Fatal(err)
	}
	func() {
		defer runtimeTrace.Stop()
		a, first := runtimeTrace.NewTask(context.Background(), "request")
		defer first.End()
		b, second := runtimeTrace.NewTask(context.Background(), "request")
		defer second.End()
		runtimeTrace.WithRegion(a, "roundtrip", func() {
			runtimeTrace.Log(a, "phase", "sent")
			runtimeTrace.Log(a, "phase", "private unsolicited")
			done := make(chan struct{})
			go func() {
				defer close(done)
				runtimeTrace.WithRegion(b, "roundtrip", func() {
					runtimeTrace.Log(b, "phase", "sent")
					runtimeTrace.Log(a, "phase", "reply")
					runtimeTrace.Log(b, "phase", "reply")
					runtimeTrace.Log(b, "unrelated", "private")
				})
			}()
			<-done
		})
	}()
	return raw.Bytes()
}

func TestRecordedLogPointsMatchReaderAndPreserveEveryOtherEvent(t *testing.T) {
	raw := captureLogPoints(t)
	points := selectedLogs(t, "phase=sent", "phase=reply")
	r, err := trace.NewReader(bytes.NewReader(raw))
	if err != nil {
		t.Fatal(err)
	}
	var want []string
	var owners []trace.TaskID
	var emitters []trace.GoID
	for {
		e, err := r.ReadEvent()
		if err == io.EOF {
			break
		}
		if err != nil {
			t.Fatal(err)
		}
		if e.Kind() != trace.EventLog {
			continue
		}
		l := e.Log()
		name, ok := points[logKey{l.Category, l.Message}]
		if !ok {
			continue
		}
		want = append(want, fmt.Sprintf("%d %d.%03d %d %q", e.Goroutine(), e.Time()/1000, e.Time()%1000, l.Task, name))
		owners = append(owners, l.Task)
		emitters = append(emitters, e.Goroutine())
	}
	if len(want) != 4 || owners[0] != owners[2] || owners[1] != owners[3] || owners[0] == owners[1] || emitters[0] == emitters[2] || emitters[1] != emitters[2] {
		t.Fatalf("fixture missed cross-goroutine case: %v", want)
	}
	var baseline, selected, diag bytes.Buffer
	if err := convert(bytes.NewReader(raw), &baseline, &diag, options{syscalls: true, wakes: true, sourceLines: true}); err != nil {
		t.Fatal(err)
	}
	if err := convert(bytes.NewReader(raw), &selected, &diag, options{syscalls: true, wakes: true, sourceLines: true, logPoints: points}); err != nil {
		t.Fatal(err)
	}
	var got []string
	for _, e := range logJSONEvents(t, selected.Bytes()) {
		if e.Ph == "i" {
			got = append(got, fmt.Sprintf("%d %s %d %q", e.Tid, e.Ts, e.Args.Task, e.Name))
		}
	}
	if !slices.Equal(got, want) {
		t.Fatalf("got %q want %q", got, want)
	}
	// The entire non-point encoded event sequence is identical. All
	// original interval edges, names, stacks and task IDs are preserved.
	read := func(b []byte, drop bool) []json.RawMessage {
		var doc struct {
			Events []json.RawMessage `json:"traceEvents"`
		}
		if err := json.Unmarshal(b, &doc); err != nil {
			t.Fatal(err)
		}
		var out []json.RawMessage
		for _, e := range doc.Events {
			if drop && bytes.HasPrefix(e, []byte(`{"ph":"i"`)) {
				continue
			}
			out = append(out, e)
		}
		return out
	}
	if !slices.EqualFunc(read(baseline.Bytes(), false), read(selected.Bytes(), true), func(a, b json.RawMessage) bool { return bytes.Equal(a, b) }) {
		t.Fatal("non-marker event changed")
	}
	if bytes.Contains(selected.Bytes(), []byte("private")) {
		t.Fatal("unrequested log payload retained")
	}
	t.Run("EV interval weights unchanged", func(t *testing.T) {
		type result struct {
			Recording struct {
				Tracks []struct {
					Tid    trace.GoID
					Weight int64
					Marks  int
				}
			}
		}
		var before, after result
		query(t, baseline.Bytes(), &before, "summary")
		query(t, selected.Bytes(), &after, "summary")
		var marks, beforeMarks int
		weights := map[trace.GoID]int64{}
		for _, tr := range before.Recording.Tracks {
			weights[tr.Tid] = tr.Weight
			beforeMarks += tr.Marks
		}
		for _, tr := range after.Recording.Tracks {
			marks += tr.Marks
			if weights[tr.Tid] != tr.Weight {
				t.Fatalf("track %d weight changed", tr.Tid)
			}
			delete(weights, tr.Tid)
		}
		if len(weights) != 0 || marks-beforeMarks != 4 {
			t.Fatalf("remaining=%v, added marks=%d", weights, marks-beforeMarks)
		}
	})
}

func TestPointSurvivesIncompleteStateOnAnotherGoroutine(t *testing.T) {
	c := newConverter(options{syscalls: true, logPoints: selectedLogs(t, "phase=sent")})
	if err := c.accept(transition(t, 10, 7, 7, trace.GoRunning, trace.GoSyscall, "call")); err != nil {
		t.Fatal(err)
	}
	if err := c.accept(logEvent(t, 8, 11, 42, "phase", "sent")); err != nil {
		t.Fatal(err)
	}
	var out, diag bytes.Buffer
	if err := c.finish(&out, &diag); err != nil {
		t.Fatal(err)
	}
	if !strings.Contains(diag.String(), "unmatched entries=1") {
		t.Fatal(diag.String())
	}
	count := 0
	for _, e := range logJSONEvents(t, out.Bytes()) {
		if e.Ph == "M" {
			continue
		}
		if e.Ph != "i" || e.Args.Task != 42 || e.Tid != 8 {
			t.Fatalf("unexpected event %+v", e)
		}
		count++
	}
	if count != 1 {
		t.Fatalf("points=%d", count)
	}
}

func TestWarmedLogPointDoesNotAllocatePerRecord(t *testing.T) {
	c := newConverter(options{logPoints: selectedLogs(t, "phase=sent")})
	c.open[7] = nil
	c.chunks = [][]byte{make([]byte, 0, 1024)}
	c.events.first = make([]eventRange, 0, 4)
	c.scratch = make([]byte, 0, 512)
	e := logEvent(t, 7, 10, 1<<40, "phase", "sent")
	allocs := testing.AllocsPerRun(1000, func() {
		c.chunks[0] = c.chunks[0][:0]
		c.events.first = c.events.first[:0]
		c.remaining = maxBytes - len(header) - len(footer)
		c.marks = 0
		if err := c.accept(e); err != nil {
			panic(err)
		}
	})
	if allocs != 0 {
		t.Fatalf("warmed selected point allocated %.2f times per record", allocs)
	}
}

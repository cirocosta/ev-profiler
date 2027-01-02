package main

import (
	"bytes"
	"context"
	"encoding/json"
	"fmt"
	"io"
	"math"
	"reflect"
	"runtime"
	runtimeTrace "runtime/trace"
	"strings"
	"testing"

	"golang.org/x/exp/trace"
)

func gcMarkEvent(t *testing.T, kind trace.EventKind, at trace.Time) trace.Event {
	t.Helper()
	e, err := trace.MakeEvent(trace.EventConfig[trace.Range]{
		Kind: kind, Goroutine: 7, Time: at,
		Details: trace.Range{Name: gcMarkName},
	})
	if err != nil {
		t.Fatal(err)
	}
	return e
}

func TestGCMarkNative(t *testing.T) {
	var raw bytes.Buffer
	if err := runtimeTrace.Start(&raw); err != nil {
		t.Fatal(err)
	}
	runtimeTrace.WithRegion(context.Background(), "collect", func() {
		runtime.GC()
		runtime.GC()
	})
	runtimeTrace.Stop()
	reader, err := trace.NewReader(bytes.NewReader(raw.Bytes()))
	if err != nil {
		t.Fatal(err)
	}
	var want []string
	var start trace.Time
	var elapsed int64
	seen := false
	for {
		e, err := reader.ReadEvent()
		if err == io.EOF {
			break
		}
		if err != nil {
			t.Fatal(err)
		}
		if e.Kind() != trace.EventRangeBegin && e.Kind() != trace.EventRangeEnd {
			continue
		}
		if e.Range().Name != gcMarkName {
			continue
		}
		if e.Range().Scope.Kind != trace.ResourceNone {
			t.Fatal("not a global range")
		}
		if e.Kind() == trace.EventRangeBegin {
			start, seen = e.Time(), true
		} else if seen {
			want = append(want, fmt.Sprintf("B %d.%03d", start/1000, start%1000), fmt.Sprintf("E %d.%03d", e.Time()/1000, e.Time()%1000))
			elapsed += int64(e.Time() - start)
			seen = false
		}
	}
	if len(want) < 4 {
		t.Fatalf("expected at least two complete native phases: %v", want)
	}
	var out, diag bytes.Buffer
	if err := convert(bytes.NewReader(raw.Bytes()), &out, &diag, options{stw: true, gcMark: true}); err != nil {
		t.Fatal(err)
	}
	var data struct {
		Events []struct {
			Phase string      `json:"ph"`
			Tid   int64       `json:"tid"`
			Ts    json.Number `json:"ts"`
		} `json:"traceEvents"`
	}
	if err := json.Unmarshal(out.Bytes(), &data); err != nil {
		t.Fatal(err)
	}
	var got []string
	for _, e := range data.Events {
		if e.Tid == int64(gcMarkTrack) && (e.Phase == "B" || e.Phase == "E") {
			got = append(got, fmt.Sprintf("%s %s", e.Phase, e.Ts))
		}
	}
	if !reflect.DeepEqual(got, want) {
		t.Fatalf("got %v want %v", got, want)
	}
	var result struct {
		Recording struct {
			Tracks []struct {
				Name string
				Tid  *uint64
			}
		}
		Selection struct{ Weight int64 }
	}
	query(t, out.Bytes(), &result, "top", "--track", "1")
	if result.Selection.Weight != elapsed || result.Recording.Tracks[0].Tid != nil || !strings.Contains(result.Recording.Tracks[0].Name, "Go GC concurrent mark") {
		t.Fatalf("global elapsed lane %v want %d", result, elapsed)
	}
}

func TestGCMarkBoundariesCombinedAndOptIn(t *testing.T) {
	const begin, end, active = trace.EventRangeBegin, trace.EventRangeEnd, trace.EventRangeActive
	opts := options{stw: true, gcAssists: true, gcMark: true}
	events := []trace.Event{
		gcMarkEvent(t, active, 1),
		gcMarkEvent(t, end, 2),
		region(t, trace.EventRegionBegin, 7, 1, 3, 0, "work"),
		gcMarkEvent(t, begin, 4),
		assistEvent(t, begin, 7, 7, 5),
		gcMarkEvent(t, active, 6),
		stwEvent(t, begin, 9, 7, "GC mark termination"),
		stwEvent(t, end, 9, 8, "GC mark termination"),
		assistEvent(t, end, 7, 7, 9),
		gcMarkEvent(t, end, 10),
		region(t, trace.EventRegionEnd, 7, 1, 11, 0, "work"),
		gcMarkEvent(t, begin, 12),
	}
	data, diag := render(t, &runtimeRangeConverter{converter: newConverter(opts)}, events...)
	if !strings.Contains(diag, "unmatched begins=1, unmatched ends=1, active events without begin=1") {
		t.Fatal(diag)
	}
	checkStacks(t, data, map[string]int{"work": 8, gcMarkName: 6, "GC mark assist": 4, "stop-the-world (GC mark termination)": 1})
	// GC lane absent when the option is off, even with the other ranges selected.
	opts.gcMark = false
	off, offDiag := render(t, &runtimeRangeConverter{converter: newConverter(opts)}, events...)
	if bytes.Contains(off, []byte(gcMarkName)) || strings.Contains(offDiag, "GC concurrent mark") {
		t.Fatal("GC mark was not opt-in")
	}
	checkStacks(t, off, map[string]int{"work": 8, "GC mark assist": 4, "stop-the-world (GC mark termination)": 1})
}

func TestGCMarkRejectsConflictsAndDropsIncompleteOnly(t *testing.T) {
	const begin, end, active = trace.EventRangeBegin, trace.EventRangeEnd, trace.EventRangeActive
	makeConverter := func() *runtimeRangeConverter {
		return &runtimeRangeConverter{converter: newConverter(options{gcMark: true, gcAssists: true})}
	}
	for _, e := range []trace.Event{gcMarkEvent(t, begin, 11), gcMarkEvent(t, end, 9)} {
		c := makeConverter()
		if err := c.accept(gcMarkEvent(t, begin, 10)); err != nil {
			t.Fatal(err)
		}
		if err := c.accept(e); err == nil {
			t.Fatal("accepted conflicting mark range")
		}
	}
	c := makeConverter()
	if err := c.accept(assistEvent(t, begin, trace.GoID(math.MaxInt64-1), 7, 1)); err == nil {
		t.Fatal("accepted collision with reserved lane")
	}
	c = makeConverter()
	if err := c.accept(gcMarkEvent(t, active, 1)); err != nil {
		t.Fatal(err)
	}
	if err := c.accept(gcMarkEvent(t, begin, 2)); err != nil {
		t.Fatal(err)
	}
	var out, diag bytes.Buffer
	if err := c.finish(&out, &diag); err == nil || out.Len() != 0 {
		t.Fatal("incomplete-only phase emitted output")
	}
	if !strings.Contains(diag.String(), "unmatched begins=1") {
		t.Fatal(diag.String())
	}
}

func TestGCMarkAndNeighborAssistLaneRemainDistinct(t *testing.T) {
	const begin, end = trace.EventRangeBegin, trace.EventRangeEnd
	// Adjacent signed IDs differ by one far outside the exact f64 range.
	// The importer must retain the two synthetic lane identities separately.
	near := trace.GoID(math.MaxInt64 - 2)
	data, diag := render(t, &runtimeRangeConverter{converter: newConverter(options{gcMark: true, gcAssists: true, stw: true})},
		gcMarkEvent(t, begin, 1),
		assistEvent(t, begin, near, 7, 2),
		stwEvent(t, begin, 7, 3, "GC mark termination"),
		stwEvent(t, end, 7, 4, "GC mark termination"),
		assistEvent(t, end, near, 7, 5),
		gcMarkEvent(t, end, 7),
	)
	if diag != "" {
		t.Fatal(diag)
	}
	var result struct {
		Recording struct {
			Tracks []struct {
				Name string
				Tid  *uint64
			}
		}
		Selection struct{ Weight int64 }
	}
	for i, want := range []struct {
		label  string
		weight int64
	}{
		{"Go GC concurrent mark", 6},
		{"Go GC mark assist", 3},
		{"Go stop-the-world", 1},
	} {
		query(t, data, &result, "top", "--track", fmt.Sprint(i+1))
		if len(result.Recording.Tracks) != 3 || result.Recording.Tracks[i].Tid != nil ||
			!strings.Contains(result.Recording.Tracks[i].Name, want.label) ||
			result.Selection.Weight != want.weight {
			t.Fatalf("synthetic lane %d: %+v", i+1, result)
		}
	}
}

func TestGCMarkEqualBoundariesAndSharedBudgets(t *testing.T) {
	const begin, end = trace.EventRangeBegin, trace.EventRangeEnd
	// Equal native boundaries remain equal in the exported JSON.
	data, diag := render(t, &runtimeRangeConverter{converter: newConverter(options{gcMark: true})},
		gcMarkEvent(t, begin, 42), gcMarkEvent(t, end, 42))
	if diag != "" {
		t.Fatal(diag)
	}
	var parsed struct {
		Events []struct {
			Phase string      `json:"ph"`
			Ts    json.Number `json:"ts"`
		} `json:"traceEvents"`
	}
	if err := json.Unmarshal(data, &parsed); err != nil {
		t.Fatal(err)
	}
	got := []string{}
	for _, e := range parsed.Events {
		if e.Phase == "B" || e.Phase == "E" {
			got = append(got, e.Ts.String())
		}
	}
	if !reflect.DeepEqual(got, []string{"0.042", "0.042"}) {
		t.Fatalf("changed equal endpoints: %v", got)
	}
	for _, tc := range []struct {
		name string
		set  func(*converter)
	}{
		{"span limit", func(c *converter) { c.starts = maxSpans }},
		{"byte limit", func(c *converter) { c.remaining = 0 }},
		{"track limit", func(c *converter) {
			for i := 0; i < maxTracks; i++ {
				c.open[trace.GoID(i)] = nil
			}
		}},
	} {
		t.Run(tc.name, func(t *testing.T) {
			c := newConverter(options{gcMark: true})
			tc.set(c)
			if err := (&runtimeRangeConverter{converter: c}).accept(gcMarkEvent(t, begin, 1)); err == nil {
				t.Fatal("accepted over-limit global phase")
			}
		})
	}
}

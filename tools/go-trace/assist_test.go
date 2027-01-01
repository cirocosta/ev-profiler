package main

import (
	"bytes"
	"context"
	"encoding/json"
	"fmt"
	"io"
	"reflect"
	"runtime"
	"runtime/debug"
	runtimeTrace "runtime/trace"
	"strings"
	"sync"
	"testing"

	"golang.org/x/exp/trace"
)

type assistNode struct {
	p    *assistNode
	data [240]byte
}

func TestMarkAssistNative(t *testing.T) {
	procs, percent := runtime.GOMAXPROCS(2), debug.SetGCPercent(25)
	defer runtime.GOMAXPROCS(procs)
	defer debug.SetGCPercent(percent)
	var raw bytes.Buffer
	if err := runtimeTrace.Start(&raw); err != nil {
		t.Fatal(err)
	}
	var retained [2][1024]*assistNode
	var wg sync.WaitGroup
	for worker := range len(retained) {
		wg.Add(1)
		go func() {
			defer wg.Done()
			runtimeTrace.WithRegion(context.Background(), "allocate", func() {
				for n := range 50000 {
					retained[worker][n%len(retained[worker])] = &assistNode{data: [240]byte{byte(n)}}
				}
			})
		}()
	}
	wg.Wait()
	runtimeTrace.Stop()
	runtime.KeepAlive(retained)

	reader, err := trace.NewReader(bytes.NewReader(raw.Bytes()))
	if err != nil {
		t.Fatal(err)
	}
	pending := make(map[trace.GoID]trace.Time)
	want := make(map[int64][]string)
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
		r := e.Range()
		if r.Name != "GC mark assist" {
			continue
		}
		g := r.Scope.Goroutine()
		if e.Kind() == trace.EventRangeBegin {
			pending[g] = e.Time()
		} else if start, ok := pending[g]; ok {
			delete(pending, g)
			tid := -int64(g) - 2
			want[tid] = append(want[tid], fmt.Sprintf("B %d.%03d", start/1000, start%1000), fmt.Sprintf("E %d.%03d", e.Time()/1000, e.Time()%1000))
		}
	}
	if len(want) == 0 {
		t.Fatal("fixture did not record any complete GC mark assist")
	}
	var out, diag bytes.Buffer
	if err := convert(bytes.NewReader(raw.Bytes()), &out, &diag, options{gcAssists: true}); err != nil {
		t.Fatal(err)
	}
	var got struct {
		Events []struct {
			Phase string      `json:"ph"`
			Tid   int64       `json:"tid"`
			Ts    json.Number `json:"ts"`
			Name  string      `json:"name"`
		} `json:"traceEvents"`
	}
	if err := json.Unmarshal(out.Bytes(), &got); err != nil {
		t.Fatal(err)
	}
	actual := make(map[int64][]string)
	for _, e := range got.Events {
		if e.Tid <= -2 && (e.Phase == "B" || e.Phase == "E") {
			if e.Phase == "B" && e.Name != "GC mark assist" {
				t.Fatalf("unexpected name %q", e.Name)
			}
			actual[e.Tid] = append(actual[e.Tid], fmt.Sprintf("%s %s", e.Phase, e.Ts))
		}
	}
	if !reflect.DeepEqual(want, actual) {
		t.Fatalf("mark-assist lane count: expected %d, actual %d", len(want), len(actual))
	}
}

func assistEvent(t *testing.T, kind trace.EventKind, actor, context trace.GoID, at trace.Time) trace.Event {
	t.Helper()
	e, err := trace.MakeEvent(trace.EventConfig[trace.Range]{
		Kind: kind, Goroutine: context, Time: at,
		Details: trace.Range{Name: "GC mark assist", Scope: trace.MakeResourceID(actor)},
	})
	if err != nil {
		t.Fatal(err)
	}
	return e
}

func TestMarkAssistCombinedLanesAndActiveSnapshot(t *testing.T) {
	const begin, end, active = trace.EventRangeBegin, trace.EventRangeEnd, trace.EventRangeActive
	c := &runtimeRangeConverter{converter: newConverter(options{stw: true, gcAssists: true})}
	data, diag := render(t, c,
		region(t, trace.EventRegionBegin, 7, 1, 10, 0, "work"),
		assistEvent(t, begin, 7, 7, 11),
		assistEvent(t, begin, 8, 8, 12),
		stwEvent(t, begin, 9, 13, "GC mark termination"),
		assistEvent(t, active, 7, 99, 14),
		stwEvent(t, end, 9, 15, "GC mark termination"),
		assistEvent(t, end, 8, 8, 18),
		assistEvent(t, end, 7, 7, 20),
		region(t, trace.EventRegionEnd, 7, 1, 30, 0, "work"),
	)
	if diag != "" {
		t.Fatal(diag)
	}
	checkStacks(t, data, map[string]int{"work": 20, "GC mark assist": 15, "stop-the-world (GC mark termination)": 2})
	var result struct {
		Recording struct {
			Tracks []struct {
				Name string
				Tid  *uint64
			}
		}
		Selection struct{ Weight int }
	}
	for i, want := range []struct {
		label  string
		weight int
	}{
		{"Go GC mark assist (goroutine 8)", 6},
		{"Go GC mark assist (goroutine 7)", 9},
		{"Go stop-the-world", 2},
		{"Goroutine 7", 20},
	} {
		query(t, data, &result, "top", "--track", fmt.Sprint(i+1))
		if len(result.Recording.Tracks) != 4 || result.Selection.Weight != want.weight ||
			!strings.Contains(result.Recording.Tracks[i].Name, want.label) ||
			(i < 3 && result.Recording.Tracks[i].Tid != nil) {
			t.Fatalf("lane %d: %+v", i+1, result)
		}
	}
}

func TestMarkAssistIncompleteAndOptIn(t *testing.T) {
	const begin, end, active = trace.EventRangeBegin, trace.EventRangeEnd, trace.EventRangeActive
	c := &runtimeRangeConverter{converter: newConverter(options{gcAssists: true})}
	data, diag := render(t, c,
		assistEvent(t, active, 7, 99, 1),
		assistEvent(t, end, 7, 7, 2),
		assistEvent(t, begin, 8, 8, 3),
		assistEvent(t, end, 8, 8, 6),
		assistEvent(t, begin, 9, 9, 7),
	)
	if !strings.Contains(diag, "unmatched begins=1, unmatched ends=1, active events without begin=1") {
		t.Fatal(diag)
	}
	checkStacks(t, data, map[string]int{"GC mark assist": 3})

	events := []trace.Event{
		region(t, trace.EventRegionBegin, 7, 1, 10, 0, "work"),
		assistEvent(t, begin, 7, 7, 11),
		assistEvent(t, end, 7, 7, 13),
		stwEvent(t, begin, 8, 14, "GC mark termination"),
		stwEvent(t, end, 8, 15, "GC mark termination"),
		region(t, trace.EventRegionEnd, 7, 1, 20, 0, "work"),
	}
	plain, plainDiag := render(t, newConverter(options{}), events...)
	stripped := []trace.Event{events[0], events[len(events)-1]}
	want, wantDiag := render(t, newConverter(options{}), stripped...)
	if !bytes.Equal(plain, want) || plainDiag != wantDiag {
		t.Fatal("opt-in intervals leaked into default output")
	}
	stw, stwDiag := render(t, &runtimeRangeConverter{converter: newConverter(options{stw: true})}, events...)
	stwWant, stwWantDiag := render(t, &runtimeRangeConverter{converter: newConverter(options{stw: true})}, events[0], events[3], events[4], events[5])
	if !bytes.Equal(stw, stwWant) || stwDiag != stwWantDiag {
		t.Fatal("assists leaked into STW-only output")
	}
}

func TestMarkAssistRejectsInconsistentAndOverLimitPairs(t *testing.T) {
	const begin, end = trace.EventRangeBegin, trace.EventRangeEnd
	first := assistEvent(t, begin, 7, 7, 10)
	for name, later := range map[string]trace.Event{
		"duplicate": assistEvent(t, begin, 7, 7, 11),
		"reversed":  assistEvent(t, end, 7, 7, 9),
	} {
		t.Run(name, func(t *testing.T) {
			c := &runtimeRangeConverter{converter: newConverter(options{gcAssists: true})}
			if err := c.accept(first); err != nil {
				t.Fatal(err)
			}
			if err := c.accept(later); err == nil {
				t.Fatal("accepted inconsistent assist")
			}
		})
	}
	for name, setup := range map[string]func(*converter){
		"spans": func(c *converter) { c.starts = maxSpans },
		"tracks": func(c *converter) {
			for g := range maxTracks {
				c.open[trace.GoID(g)] = nil
			}
		},
		"bytes": func(c *converter) { c.remaining = 0 },
	} {
		t.Run(name, func(t *testing.T) {
			c := &runtimeRangeConverter{converter: newConverter(options{gcAssists: true})}
			setup(c.converter)
			if err := c.accept(first); err == nil {
				t.Fatal("accepted an over-limit assist")
			}
		})
	}
	if _, err := assistTrack(trace.GoID(1<<63 - 1)); err == nil {
		t.Fatal("accepted a track ID that would overflow")
	}
	if got, err := assistTrack(trace.GoID(1<<63 - 2)); err != nil || got != -1<<63 {
		t.Fatalf("largest representable actor: got=%d err=%v", got, err)
	}
}

func TestMarkAssistIncompleteOnlyFailsWithoutOutput(t *testing.T) {
	c := &runtimeRangeConverter{converter: newConverter(options{gcAssists: true})}
	if err := c.accept(assistEvent(t, trace.EventRangeActive, 7, 8, 1)); err != nil {
		t.Fatal(err)
	}
	if err := c.accept(assistEvent(t, trace.EventRangeBegin, 8, 8, 2)); err != nil {
		t.Fatal(err)
	}
	var out, diag bytes.Buffer
	if err := c.finish(&out, &diag); err == nil || out.Len() != 0 ||
		!strings.Contains(diag.String(), "unmatched begins=1") ||
		!strings.Contains(diag.String(), "active events without begin=1") {
		t.Fatalf("err=%v out=%d diag=%s", err, out.Len(), &diag)
	}
}

package main

import (
	"bytes"
	"context"
	"encoding/json"
	"fmt"
	"io"
	"runtime"
	runtimeTrace "runtime/trace"
	"strings"
	"testing"

	"golang.org/x/exp/trace"
)

func stwEvent(t *testing.T, kind trace.EventKind, g trace.GoID, at trace.Time, reason string) trace.Event {
	t.Helper()
	event, err := trace.MakeEvent(trace.EventConfig[trace.Range]{
		Kind: kind, Goroutine: g, Time: at,
		Details: trace.Range{Name: "stop-the-world (" + reason + ")", Scope: trace.MakeResourceID(g)},
	})
	if err != nil {
		t.Fatal(err)
	}
	return event
}

func TestStopTheWorldNative(t *testing.T) {
	var raw bytes.Buffer
	if err := runtimeTrace.Start(&raw); err != nil {
		t.Fatal(err)
	}
	runtimeTrace.WithRegion(context.Background(), "collect", func() {
		runtime.GC()
		runtime.GC()
	})
	runtimeTrace.Stop()

	// Compare output boundaries and reason to the original saved trace reader.
	reader, err := trace.NewReader(bytes.NewReader(raw.Bytes()))
	if err != nil {
		t.Fatal(err)
	}
	var want []string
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
		if !strings.HasPrefix(r.Name, "stop-the-world (") {
			continue
		}
		if e.Kind() == trace.EventRangeBegin {
			want = append(want, fmt.Sprintf("B %d.%03d %s", e.Time()/1000, e.Time()%1000, r.Name))
		} else {
			want = append(want, fmt.Sprintf("E %d.%03d ", e.Time()/1000, e.Time()%1000))
		}
	}
	if len(want) < 4 || len(want)%2 != 0 {
		t.Fatalf("expected complete native STW pairs: %v", want)
	}
	var out, diag bytes.Buffer
	if err := convert(bytes.NewReader(raw.Bytes()), &out, &diag, options{stw: true}); err != nil {
		t.Fatal(err)
	}
	if diag.Len() != 0 {
		t.Fatal(diag.String())
	}
	var data struct {
		Events []struct {
			Phase string      `json:"ph"`
			Tid   int64       `json:"tid"`
			Ts    json.Number `json:"ts"`
			Name  string      `json:"name"`
		} `json:"traceEvents"`
	}
	if err := json.Unmarshal(out.Bytes(), &data); err != nil {
		t.Fatal(err)
	}
	var got []string
	for _, e := range data.Events {
		if e.Tid == -1 && (e.Phase == "B" || e.Phase == "E") {
			got = append(got, fmt.Sprintf("%s %s %s", e.Phase, e.Ts, e.Name))
		}
	}
	if strings.Join(got, "\n") != strings.Join(want, "\n") {
		t.Fatalf("STW edges %v, want %v", got, want)
	}
}

func TestStopTheWorldBoundariesAndTrack(t *testing.T) {
	const begin, end = trace.EventRangeBegin, trace.EventRangeEnd
	data, diag := render(t, &runtimeRangeConverter{converter: newConverter(options{stw: true})},
		stwEvent(t, end, 8, 1, "unmatched"),
		region(t, trace.EventRegionBegin, 7, 1, 10, 0, "work"),
		stwEvent(t, begin, 7, 11, "GC sweep termination"),
		stwEvent(t, end, 7, 17, "GC sweep termination"),
		region(t, trace.EventRegionEnd, 7, 1, 30, 0, "work"),
		stwEvent(t, begin, 8, 31, "cut"),
	)
	if !strings.Contains(diag, "unmatched begins=1, unmatched ends=1") {
		t.Fatalf("diagnostic %q", diag)
	}
	if bytes.Contains(data, []byte("stop-the-world (cut)")) || bytes.Contains(data, []byte("stop-the-world (unmatched)")) {
		t.Fatalf("retained incomplete range: %s", data)
	}
	checkStacks(t, data, map[string]int{"work": 20, "stop-the-world (GC sweep termination)": 6})
	var got struct {
		Recording struct {
			Tracks []struct {
				Name string
				Tid  *uint64
			}
		}
		Selection struct {
			Weight int
		}
	}
	query(t, data, &got, "top", "--track", "1")
	if len(got.Recording.Tracks) != 2 || got.Recording.Tracks[0].Tid != nil ||
		!strings.Contains(got.Recording.Tracks[0].Name, "Go stop-the-world") || got.Selection.Weight != 6 {
		t.Fatalf("wrong runtime lane %+v", got)
	}
	query(t, data, &got, "top", "--track", "2")
	if got.Selection.Weight != 20 {
		t.Fatalf("goroutine region changed: %+v", got.Selection)
	}
}

func TestStopTheWorldOptInAndUnrelatedRanges(t *testing.T) {
	gc := func(kind trace.EventKind, at trace.Time) trace.Event {
		e, err := trace.MakeEvent(trace.EventConfig[trace.Range]{
			Kind: kind, Goroutine: 7, Time: at,
			Details: trace.Range{Name: "GC concurrent mark phase"},
		})
		if err != nil {
			t.Fatal(err)
		}
		return e
	}
	events := []trace.Event{
		region(t, trace.EventRegionBegin, 7, 1, 1, 0, "work"),
		gc(trace.EventRangeBegin, 2),
		gc(trace.EventRangeEnd, 3),
		region(t, trace.EventRegionEnd, 7, 1, 4, 0, "work"),
	}
	base, baseDiag := render(t, newConverter(options{}), events...)
	selected, selectedDiag := render(t, &runtimeRangeConverter{converter: newConverter(options{stw: true})}, events...)
	if !bytes.Equal(base, selected) || baseDiag != selectedDiag {
		t.Fatal("unrelated GC ranges changed output")
	}
	off, offDiag := render(t, newConverter(options{}), append(events,
		stwEvent(t, trace.EventRangeBegin, 7, 5, "GC mark termination"),
		stwEvent(t, trace.EventRangeEnd, 7, 8, "GC mark termination"),
	)...)
	if !bytes.Equal(base, off) || baseDiag != offDiag {
		t.Fatal("STW leaked into default output")
	}
}

func TestRejectInconsistentStopTheWorldRanges(t *testing.T) {
	const begin, end = trace.EventRangeBegin, trace.EventRangeEnd
	for name, event := range map[string]trace.Event{
		"overlap": stwEvent(t, begin, 7, 5, "second"),
		"reason":  stwEvent(t, end, 7, 5, "second"),
		"actor":   stwEvent(t, end, 8, 5, "first"),
		"reverse": stwEvent(t, end, 7, 0, "first"),
	} {
		t.Run(name, func(t *testing.T) {
			c := &runtimeRangeConverter{converter: newConverter(options{stw: true})}
			if err := c.accept(stwEvent(t, begin, 7, 1, "first")); err != nil {
				t.Fatal(err)
			}
			if err := c.accept(event); err == nil {
				t.Fatal("accepted inconsistent STW range")
			}
		})
	}
}

func TestStopTheWorldUsesExistingLimits(t *testing.T) {
	e := stwEvent(t, trace.EventRangeBegin, 7, 1, "GC sweep termination")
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
			c := &runtimeRangeConverter{converter: newConverter(options{stw: true})}
			setup(c.converter)
			if err := c.accept(e); err == nil {
				t.Fatal("accepted an over-limit STW range")
			}
		})
	}
}

func TestStopTheWorldOnlyAndIncomplete(t *testing.T) {
	const begin, end = trace.EventRangeBegin, trace.EventRangeEnd
	data, diag := render(t, &runtimeRangeConverter{converter: newConverter(options{stw: true})},
		stwEvent(t, begin, 7, 1, "GC mark termination"),
		stwEvent(t, end, 7, 9, "GC mark termination"),
	)
	if diag != "" {
		t.Fatal(diag)
	}
	checkStacks(t, data, map[string]int{"stop-the-world (GC mark termination)": 8})

	c := &runtimeRangeConverter{converter: newConverter(options{stw: true})}
	if err := c.accept(stwEvent(t, begin, 7, 1, "GC mark termination")); err != nil {
		t.Fatal(err)
	}
	var out, notes bytes.Buffer
	if err := c.finish(&out, &notes); err == nil || out.Len() != 0 || !strings.Contains(notes.String(), "unmatched begins=1") {
		t.Fatalf("incomplete-only range: err=%v output=%d notes=%s", err, out.Len(), &notes)
	}
}

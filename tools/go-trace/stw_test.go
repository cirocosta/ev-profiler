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

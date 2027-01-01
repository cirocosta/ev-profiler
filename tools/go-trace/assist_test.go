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

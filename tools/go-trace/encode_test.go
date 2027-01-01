package main

import (
	"bytes"
	"encoding/json"
	"fmt"
	"strings"
	"testing"

	"golang.org/x/exp/trace"
)

// Independent reference keeps the previous JSON Number field shape.
func referenceEvent(e event, at trace.Time, present bool) ([]byte, error) {
	var ts json.Number
	if present {
		ts = json.Number(fmt.Sprintf("%d.%03d", at/1000, at%1000))
	}
	return json.Marshal(struct {
		Phase    string      `json:"ph"`
		PID      int         `json:"pid"`
		G        trace.GoID  `json:"tid"`
		Time     json.Number `json:"ts,omitempty"`
		Name     string      `json:"name,omitempty"`
		Category string      `json:"cat,omitempty"`
		Scope    string      `json:"s,omitempty"`
		Args     any         `json:"args,omitempty"`
	}{e.Phase, e.PID, e.G, ts, e.Name, e.Category, e.Scope, e.Args})
}

func TestAppendEventMatchesStandardJSON(t *testing.T) {
	var ascii []string
	for i := 0; i < 128; i++ {
		ascii = append(ascii, string(rune(i)))
	}
	names := append(ascii, "", "compute", "quote\"slash\\", "é🚀", "\u2028\u2029", "<tag>&", "bad\xff")
	args := []any{nil, regionArgs{TaskID: 0}, regionArgs{TaskID: ^trace.TaskID(0)}, &regionArgs{TaskID: 0}, &regionArgs{TaskID: ^trace.TaskID(0)}, wakeArgs{WakerID: 0}, wakeArgs{WakerID: trace.NoGoroutine}, threadNameArgs{Name: "Goroutine"}, threadNameArgs{Name: "<&>\u2028"}, &sourceArgs{File: "file.go", Line: ^uint32(0)}, &sourceArgs{File: "quote\"<&>", Line: 1}, map[string]int{"other": -1}, (*regionArgs)(nil), (*sourceArgs)(nil)}
	times := []trace.Time{-1, 0, 1, 999, 1000, 9_007_199_254_740_993, 1<<63 - 1}
	for _, name := range names {
		for _, arg := range args {
			for _, at := range times {
				e := event{Phase: "B", PID: 1, G: trace.GoID(-1), Name: name, Category: "go.region", Args: arg}
				if at >= 0 {
					e.Time = timestamp(at)
				}
				want, err := referenceEvent(e, at, at >= 0)
				got, actual := appendEvent([]byte("prefix"), e)
				if (err != nil) != (actual != nil) {
					t.Fatalf("name=%q args=%#v time=%d: standard %v, fast %v", name, arg, at, err, actual)
				}
				if err == nil && !bytes.Equal(got, append([]byte("prefix"), want...)) {
					t.Fatalf("name=%q args=%#v time=%d: got %q want %q", name, arg, at, got, want)
				}
			}
		}
	}
}

func TestEventSlabsPreserveRangesAndBudget(t *testing.T) {
	c := newConverter(options{})
	var want [][]byte
	for _, name := range []string{"short", strings.Repeat("x", 100<<10), "\u2028<&", "last"} {
		e := event{Phase: "B", PID: 1, G: 7, Name: name, Time: timestamp(1001), Args: regionArgs{TaskID: 0}}
		data, err := json.Marshal(e)
		if err != nil {
			t.Fatal(err)
		}
		if err := c.emit(e); err != nil {
			t.Fatal(err)
		}
		want = append(want, data)
	}
	if len(c.chunks) < 2 {
		t.Fatal("large event did not create a new slab")
	}
	for i := range c.events.len() {
		r := c.events.at(i)
		if got := c.chunks[r.chunk][r.start:r.end]; !bytes.Equal(got, want[i]) {
			t.Fatalf("range %d does not match", i)
		}
	}
	e := event{Phase: "E", PID: 1, G: 7, Time: timestamp(1002)}
	data, err := json.Marshal(e)
	if err != nil {
		t.Fatal(err)
	}
	c.remaining = len(data) + 1
	if err := c.emit(e); err != nil || c.remaining != 0 {
		t.Fatalf("exact fit: %v, remaining=%d", err, c.remaining)
	}
	prior := c.events.len()
	if err := c.emit(e); err == nil || c.events.len() != prior {
		t.Fatal("over-budget event was retained")
	}
}
func FuzzAppendEventMatchesStandardJSON(f *testing.F) {
	f.Add("plain", "go.region", uint64(0), true, int64(0), uint64(0), uint8(0))
	f.Add("quotes\"<>\u2028", "unicode🚀", uint64(1<<63-1), true, int64(-1), ^uint64(0), uint8(1))
	f.Add("invalid\xff", "control\x00", uint64(1), false, int64(1<<63-1), uint64(1), uint8(2))
	f.Add("source", "file\"🚀.go", uint64(100), true, int64(7), uint64(9), uint8(3))
	f.Add("phase=work dispatch", "go.log", uint64(1<<63-1), true, int64(7), ^uint64(0), uint8(132))
	f.Add("phase=é<&", "go.log", uint64(100), true, int64(8), uint64(1<<40), uint8(132))
	f.Fuzz(func(t *testing.T, name, cat string, raw uint64, present bool, g int64, id uint64, kind uint8) {
		if len(name) > 4096 || len(cat) > 4096 {
			t.Skip()
		}
		var args any
		switch kind % 6 {
		case 0:
			args = regionArgs{TaskID: trace.TaskID(id)}
		case 1:
			args = wakeArgs{WakerID: trace.GoID(g)}
		case 2:
			args = threadNameArgs{Name: name}
		case 3:
			args = &sourceArgs{File: cat, Line: uint32(id)}
		case 4:
			args = &regionArgs{TaskID: trace.TaskID(id)}
		}
		at := trace.Time(raw & ((1 << 63) - 1))
		e := event{Phase: "B", PID: 1, G: trace.GoID(g), Name: name, Category: cat, Args: args}
		if kind&0x80 != 0 {
			e.Phase, e.Scope = "i", "t"
		}
		if present {
			e.Time = timestamp(at)
		}
		want, err := referenceEvent(e, at, present)
		got, actual := appendEvent(nil, e)
		if (err != nil) != (actual != nil) || (err == nil && !bytes.Equal(want, got)) {
			t.Fatalf("standard=%q err=%v fast=%q err=%v", want, err, got, actual)
		}
	})
}

func TestEscapedEventExpansionCannotSpendOutputBudget(t *testing.T) {
	c := newConverter(options{})
	if err := c.emit(event{Phase: "B", G: 7, Name: "before"}); err != nil {
		t.Fatal(err)
	}
	prior := c.events.at(0)
	before := bytes.Clone(c.chunks[prior.chunk][prior.start:prior.end])
	c.remaining = 20000
	// The raw name fits, but default JSON HTML escaping expands it 6x.
	if err := c.emit(event{Phase: "B", G: 7, Name: strings.Repeat("<", 10000)}); err == nil {
		t.Fatal("escaped event over budget was accepted")
	}
	if c.events.len() != 1 || c.remaining != 20000 || !bytes.Equal(before, c.chunks[prior.chunk][prior.start:prior.end]) {
		t.Fatal("over-budget fallback changed committed output")
	}
}

func TestSourceScratchIsNotRetainedOrAliased(t *testing.T) {
	c := newConverter(options{})
	for _, file := range []string{"first.go", "second.go"} {
		if err := c.emitSource(event{Phase: "B", G: 7, Name: "work"}, file, 9); err != nil {
			t.Fatal(err)
		}
		if c.sourceScratch != (sourceArgs{}) {
			t.Fatal("source scratch retains the reader's string")
		}
	}
	for i, want := range []string{"first.go", "second.go"} {
		r := c.events.at(i)
		if !bytes.Contains(c.chunks[r.chunk][r.start:r.end], []byte(want)) {
			t.Fatalf("stored event %d lost source %s", i, want)
		}
	}
	c.remaining = 1
	if err := c.emitSource(event{Phase: "B", G: 7, Name: "work"}, "failed.go", 9); err == nil || c.sourceScratch != (sourceArgs{}) {
		t.Fatal("source scratch retained on failure")
	}
}

func TestTaskScratchDoesNotAliasPreviousPoint(t *testing.T) {
	c := newConverter(options{})
	for i, id := range []trace.TaskID{0, 1 << 40, ^trace.TaskID(0)} {
		e := event{Phase: "i", Scope: "t", G: 7, Time: timestamp(1001), Name: "phase=é<&", Category: "go.log"}
		if err := c.emitTask(e, id); err != nil {
			t.Fatal(err)
		}
		if c.taskScratch != (regionArgs{}) {
			t.Fatal("task scratch not cleared")
		}
		e.PID, e.Args = 1, regionArgs{TaskID: id}
		want, err := json.Marshal(e)
		if err != nil {
			t.Fatal(err)
		}
		r := c.events.at(i)
		if got := c.chunks[r.chunk][r.start:r.end]; !bytes.Equal(got, want) {
			t.Fatalf("point %d: got %s want %s", i, got, want)
		}
	}
	// The previous output must still contain its original ID after reuse.
	for i, id := range []trace.TaskID{0, 1 << 40, ^trace.TaskID(0)} {
		r := c.events.at(i)
		var got struct{ Args regionArgs }
		if err := json.Unmarshal(c.chunks[r.chunk][r.start:r.end], &got); err != nil || got.Args.TaskID != id {
			t.Fatalf("point %d lost task: %+v %v", i, got, err)
		}
	}
	c.remaining = 1
	if err := c.emitTask(event{Phase: "i", Scope: "t", G: 7, Name: "failed"}, 1<<40); err == nil || c.taskScratch != (regionArgs{}) {
		t.Fatal("task scratch retained on failure")
	}
}

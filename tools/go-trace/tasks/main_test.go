package main

import (
	"bytes"
	"context"
	"crypto/sha256"
	"encoding/json"
	"fmt"
	"io"
	"math"
	"os"
	runtimeTrace "runtime/trace"
	"strings"
	"testing"
	"unicode/utf8"

	"golang.org/x/exp/trace"
)

func TestNativeTaskEdges(t *testing.T) {
	raw, err := os.ReadFile("testdata/request.trace")
	if err != nil {
		t.Fatal(err)
	}
	var out bytes.Buffer
	if err := convert(bytes.NewReader(raw), &out, int64(len(raw)), 6, 50); err != nil {
		t.Fatal(err)
	}
	const want = "35da0f294018e9f83c477a9cd7b0c2bfd3ba48f6a652710409acbd7889d54126"
	if got := fmt.Sprintf("%x", sha256.Sum256(out.Bytes())); got != want {
		t.Fatalf("native catalog %s: %s", got, out.String())
	}
	for _, c := range []struct {
		input        []byte
		size         int64
		edges, types int
	}{
		{raw, int64(len(raw) - 1), maxEdges, maxTypeBytes},
		{raw, maxInput, 5, maxTypeBytes},
		{raw, maxInput, maxEdges, 1},
		{raw[:len(raw)/2], maxInput, maxEdges, maxTypeBytes},
	} {
		var invalid bytes.Buffer
		if err := convert(bytes.NewReader(c.input), &invalid, c.size, c.edges, c.types); err == nil || invalid.Len() != 0 {
			t.Fatalf("invalid input emitted output: %v, %d bytes", err, invalid.Len())
		}
	}
	var empty bytes.Buffer
	if err := convert(bytes.NewReader(raw[:16]), &empty, 16, 0, 0); err != nil || empty.String() != `{"schema":1,"edges":[]}`+"\n" {
		t.Fatalf("empty %s, %v", empty.String(), err)
	}
	if err := convert(bytes.NewReader(raw), shortWriter{}, maxInput, maxEdges, maxTypeBytes); err != io.ErrShortWrite {
		t.Fatalf("short writer error: %v", err)
	}
}

type shortWriter struct{}

func (shortWriter) Write(p []byte) (int, error) { return len(p) - 1, nil }

func TestExactTaskFields(t *testing.T) {
	for _, name := range []string{"request", "", "quote\" slash\\\n\t\x00", "<script>&", "日本語 😀", "\u2028\u2029", strings.Repeat("x", maxTypeLength)} {
		e := edge{at: math.MinInt64, id: math.MaxUint64, parent: math.MaxUint64 - 1, actor: math.MinInt64, name: name, begin: true}
		raw, err := appendEdge(nil, e)
		if err != nil {
			t.Fatal(err)
		}
		var got map[string]string
		if err := json.Unmarshal(raw, &got); err != nil {
			t.Fatal(err)
		}
		if got["type"] != name || got["trace_time_ns"] != "-9223372036854775808" || got["task_id"] != "18446744073709551615" || got["parent_task_id"] != "18446744073709551614" || got["goroutine_id"] != "-9223372036854775808" || got["kind"] != "begin" {
			t.Fatal(got)
		}
	}
	var c catalog
	for _, name := range []string{strings.Repeat("x", maxTypeLength+1), string([]byte{0xff})} {
		if utf8.ValidString(name) && len(name) <= maxTypeLength {
			t.Fatal("bad control setup")
		}
		if err := c.add(edge{name: name}, 1, maxTypeBytes); err == nil {
			t.Fatal("invalid type accepted")
		}
	}
	if err := c.add(edge{name: "abc"}, 2, 3); err != nil {
		t.Fatal(err)
	}
	if err := c.add(edge{name: "x"}, 2, 3); err == nil {
		t.Fatal("total byte cap ignored")
	}
	if err := c.add(edge{name: ""}, 1, 3); err == nil {
		t.Fatal("edge cap ignored")
	}
}

func BenchmarkTaskEdgeEncoding(b *testing.B) {
	var buf [256]byte
	var sink []byte
	e := edge{at: 11528304259931392, id: trace.TaskID(2), parent: trace.NoTask, actor: 1, name: "request", begin: true}
	b.ReportAllocs()
	for b.Loop() {
		var err error
		sink, err = appendEdge(buf[:0], e)
		if err != nil {
			b.Fatal(err)
		}
	}
	if len(sink) == 0 {
		b.Fatal("empty")
	}
}

func BenchmarkNativeTaskCatalog(b *testing.B) {
	path := os.Getenv("TASK_TRACE")
	if path == "" {
		path = "testdata/request.trace"
	}
	raw, err := os.ReadFile(path)
	if err != nil {
		b.Fatal(err)
	}
	b.ReportAllocs()
	for b.Loop() {
		if err := convert(bytes.NewReader(raw), io.Discard, maxInput, maxEdges, maxTypeBytes); err != nil {
			b.Fatal(err)
		}
	}
}

func TestTypeEncodingMatchesJSONMarshal(t *testing.T) {
	for i := 0; i <= 0x10ffff; i += 17 {
		name := "prefix" + string(rune(i)) + "suffix"
		want, err := json.Marshal(name)
		if err != nil {
			t.Fatal(err)
		}
		got, err := appendType(nil, name)
		if err != nil || !bytes.Equal(want, got) {
			t.Fatalf("type encoding %q: %s vs %s", name, want, got)
		}
	}
	for i := 0; i <= 127; i++ {
		name := string(rune(i))
		want, _ := json.Marshal(name)
		got, err := appendType(nil, name)
		if err != nil || !bytes.Equal(want, got) {
			t.Fatalf("ASCII %d: %s vs %s", i, want, got)
		}
	}
}

func TestNativeRepeatedEndAndEmptyType(t *testing.T) {
	raw, err := os.ReadFile("testdata/repeated.trace")
	if err != nil {
		t.Fatal(err)
	}
	var out bytes.Buffer
	if err := convert(bytes.NewReader(raw), &out, maxInput, 5, maxTypeBytes); err != nil {
		t.Fatal(err)
	}
	// The second End has empty reader metadata, as does the genuinely
	// empty type at a different task begin. Both observations survive.
	const want = "6d153e88a0f3d9296a027f53698106c7c7880f8d82b156b074f0d3598faab108"
	if got := fmt.Sprintf("%x", sha256.Sum256(out.Bytes())); got != want {
		t.Fatalf("native catalog %s: %s", got, out.String())
	}
}

// Isolate storage from native decoding and JSON. Use the same edge count as
// the dense native trace control; this benchmark does not prove end-to-end
// performance by itself.
func BenchmarkCatalogAdd(b *testing.B) {
	b.ReportAllocs()
	for b.Loop() {
		var c catalog
		for i := range 100_000 {
			if err := c.add(edge{id: trace.TaskID(i), name: "request"}, maxEdges, maxTypeBytes); err != nil {
				b.Fatal(err)
			}
		}
	}
}

// Native capture with enough recorded edges to fill and cross several
// blocks. The generated IDs and times vary, so compare each record to the
// independent reader instead of expecting fixed values.
func TestCatalogBlocksNative(t *testing.T) {
	var raw bytes.Buffer
	if err := runtimeTrace.Start(&raw); err != nil {
		t.Fatal(err)
	}
	const tasks = 5000
	for range tasks {
		_, task := runtimeTrace.NewTask(context.Background(), "work")
		task.End()
	}
	runtimeTrace.Stop()
	var out bytes.Buffer
	if err := convert(bytes.NewReader(raw.Bytes()), &out, maxInput, tasks*2, tasks*2*len("work")); err != nil {
		t.Fatal(err)
	}
	var got struct{ Edges []map[string]string }
	if err := json.Unmarshal(out.Bytes(), &got); err != nil {
		t.Fatal(err)
	}
	if len(got.Edges) != tasks*2 {
		t.Fatalf("got %d edges", len(got.Edges))
	}
	reader, err := trace.NewReader(bytes.NewReader(raw.Bytes()))
	if err != nil {
		t.Fatal(err)
	}
	i := 0
	for {
		ev, err := reader.ReadEvent()
		if err == io.EOF {
			break
		}
		if err != nil {
			t.Fatal(err)
		}
		kind := ev.Kind()
		if kind != trace.EventTaskBegin && kind != trace.EventTaskEnd {
			continue
		}
		task := ev.Task()
		if i >= len(got.Edges) {
			t.Fatalf("reader produced extra edge %d", i)
		}
		row := got.Edges[i]
		wantKind := "begin"
		if kind == trace.EventTaskEnd {
			wantKind = "end"
		}
		if row["kind"] != wantKind || row["task_id"] != fmt.Sprint(task.ID) || row["parent_task_id"] != fmt.Sprint(task.Parent) || row["goroutine_id"] != fmt.Sprint(ev.Goroutine()) || row["trace_time_ns"] != fmt.Sprint(ev.Time()) || row["type"] != task.Type {
			t.Fatalf("edge %d mismatch: %v", i, row)
		}
		i++
	}
	if i != len(got.Edges) {
		t.Fatalf("reader saw %d edges", i)
	}
	// Exceeding limits after several allocated blocks still publishes no output.
	for _, limits := range [][2]int{{tasks*2 - 1, maxTypeBytes}, {tasks * 2, tasks*2*len("work") - 1}} {
		out.Reset()
		if err := convert(bytes.NewReader(raw.Bytes()), &out, maxInput, limits[0], limits[1]); err == nil || out.Len() != 0 {
			t.Fatalf("limit %v wrote %d bytes: %v", limits, out.Len(), err)
		}
	}
}

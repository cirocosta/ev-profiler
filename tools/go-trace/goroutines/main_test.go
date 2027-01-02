package main

import (
	"bytes"
	"encoding/json"
	"io"
	"os"
	"strconv"
	"strings"
	"testing"

	"golang.org/x/exp/trace"
)

type row struct {
	Kind       string `json:"kind"`
	Time       string `json:"trace_time_ns"`
	Target     string `json:"goroutine_id"`
	Context    string `json:"context_goroutine_id"`
	From       string `json:"from"`
	To         string `json:"to"`
	TargetTop  string `json:"target_top_function,omitempty"`
	ContextTop string `json:"context_top_function,omitempty"`
}

type output struct {
	Schema int   `json:"schema"`
	Edges  []row `json:"edges"`
}

func readFixture(t *testing.T) []byte {
	t.Helper()
	data, err := os.ReadFile("testdata/lifecycle.trace")
	if err != nil {
		t.Fatal(err)
	}
	return data
}

func decode(t *testing.T, data []byte, functions bool) output {
	t.Helper()
	var buf bytes.Buffer
	if err := convert(bytes.NewReader(data), &buf, functions, maxInput, maxEdges, maxNameBytes); err != nil {
		t.Fatal(err)
	}
	var got output
	if err := json.Unmarshal(buf.Bytes(), &got); err != nil {
		t.Fatal(err)
	}
	return got
}

func TestNativeLifecycle(t *testing.T) {
	data := readFixture(t)
	got := decode(t, data, true)
	if got.Schema != 1 {
		t.Fatal(got.Schema)
	}
	r, err := trace.NewReader(bytes.NewReader(data))
	if err != nil {
		t.Fatal(err)
	}
	var want []row
	var preID string
	// Independent native reader comparison, using its exact state pairs
	// rather than inferring a birth from the first occurrence of a G ID.
	for {
		e, err := r.ReadEvent()
		if err == io.EOF {
			break
		}
		if err != nil {
			t.Fatal(err)
		}
		if e.Kind() == trace.EventLog {
			log := e.Log()
			if log.Category == "fixture" && log.Message == "preexisting-release" {
				preID = strconv.FormatInt(int64(e.Goroutine()), 10)
			}
		}
		if e.Kind() != trace.EventStateTransition {
			continue
		}
		st := e.StateTransition()
		if st.Resource.Kind != trace.ResourceGoroutine {
			continue
		}
		from, to := st.Goroutine()
		var kind string
		switch {
		case from == to:
			continue
		case from == trace.GoUndetermined:
			kind = "observed"
		case from == trace.GoNotExist:
			kind = "create"
		case to == trace.GoNotExist:
			kind = "destroy"
		default:
			continue
		}
		item := row{
			Kind: kind, Time: strconv.FormatInt(int64(e.Time()), 10),
			Target:  strconv.FormatInt(int64(st.Resource.Goroutine()), 10),
			Context: strconv.FormatInt(int64(e.Goroutine()), 10),
			From:    stateWord(from), To: stateWord(to),
		}
		for f := range st.Stack.Frames() {
			item.TargetTop = f.Func
			break
		}
		if kind == "create" {
			for f := range e.Stack().Frames() {
				item.ContextTop = f.Func
				break
			}
		}
		want = append(want, item)
	}
	if len(got.Edges) != len(want) {
		t.Fatalf("edges %d != %d", len(got.Edges), len(want))
	}
	for i, w := range want {
		if got.Edges[i] != w {
			t.Fatalf("row %d: got %+v want %+v", i, got.Edges[i], w)
		}
	}
	// In this saved native fixture, the short worker starts and ends
	// during capture; lingering starts but has no recorded destroy;
	// the preexisting goroutine is first observed waiting and destroyed.
	byG := make(map[string][]row)
	for _, e := range got.Edges {
		byG[e.Target] = append(byG[e.Target], e)
	}
	var short, late []row
	for _, e := range got.Edges {
		if e.Kind == "create" {
			switch e.TargetTop {
			case "main.shortWorker":
				short = byG[e.Target]
			case "main.lingering":
				late = byG[e.Target]
			}
		}
	}
	pre := byG[preID]
	if len(short) != 2 || short[0].Kind != "create" || short[1].Kind != "destroy" ||
		short[0].TargetTop != "main.shortWorker" || short[0].ContextTop != "main.main" ||
		short[0].Target == short[0].Context {
		t.Fatalf("short worker %+v", short)
	}
	if len(late) != 1 || late[0].Kind != "create" || late[0].TargetTop != "main.lingering" {
		t.Fatalf("lingering worker %+v", late)
	}
	if len(pre) != 2 || pre[0].Kind != "observed" || pre[0].To != "waiting" || pre[1].Kind != "destroy" {
		t.Fatalf("preexisting worker %+v", pre)
	}
	plain := decode(t, data, false)
	for i := range got.Edges {
		got.Edges[i].TargetTop, got.Edges[i].ContextTop = "", ""
	}
	if len(plain.Edges) != len(got.Edges) {
		t.Fatal("functions option changed edge count")
	}
	for i, e := range plain.Edges {
		if e != got.Edges[i] {
			t.Fatalf("plain row %d differs: %+v vs %+v", i, e, got.Edges[i])
		}
	}
}

func stateWord(s trace.GoState) string {
	switch s {
	case trace.GoUndetermined:
		return "undetermined"
	case trace.GoNotExist:
		return "not-exist"
	case trace.GoRunnable:
		return "runnable"
	case trace.GoRunning:
		return "running"
	case trace.GoWaiting:
		return "waiting"
	case trace.GoSyscall:
		return "syscall"
	default:
		return "unknown"
	}
}

func TestLimitsAndPhysicalEOF(t *testing.T) {
	data := readFixture(t)
	full := decode(t, data, true)
	names := 0
	for _, e := range full.Edges {
		names += len(e.TargetTop) + len(e.ContextTop)
	}
	for _, tc := range []struct {
		data         []byte
		in           int64
		edges, names int
	}{
		{data, int64(len(data)) - 1, maxEdges, maxNameBytes},
		{data, maxInput, len(full.Edges) - 1, maxNameBytes},
		{data, maxInput, maxEdges, names - 1},
		{data[:len(data)-1], maxInput, maxEdges, maxNameBytes},
	} {
		var out bytes.Buffer
		if err := convert(bytes.NewReader(tc.data), &out, true, tc.in, tc.edges, tc.names); err == nil || out.Len() != 0 {
			t.Fatalf("invalid conversion returned err=%v, bytes=%d", err, out.Len())
		}
	}
	var out bytes.Buffer
	if err := convert(bytes.NewReader(data), &out, true, int64(len(data))+1, len(full.Edges), names); err != nil {
		t.Fatal(err)
	}
	if err := convert(bytes.NewReader(data), shortWriter{}, false, maxInput, maxEdges, maxNameBytes); err == nil {
		t.Fatal("short write succeeded")
	}
}

type shortWriter struct{}

func (shortWriter) Write(p []byte) (int, error) { return len(p) - 1, nil }

func TestExactWireAndBounds(t *testing.T) {
	e := edge{kind: created, at: 1<<60 + 23, target: 1<<61 + 7, actor: trace.NoGoroutine,
		from: trace.GoNotExist, to: trace.GoWaiting, targetTop: "x<\n\"☃", contextTop: "y"}
	var c catalog
	if err := c.add(e, 1, len(e.targetTop)+len(e.contextTop)); err != nil {
		t.Fatal(err)
	}
	if err := c.add(e, 1, maxNameBytes); err == nil {
		t.Fatal("edge limit exceeded")
	}
	got, err := appendEdge(nil, e)
	if err != nil {
		t.Fatal(err)
	}
	want, err := json.Marshal(row{Kind: "create", Time: "1152921504606846999", Target: "2305843009213693959",
		Context: "-1", From: "not-exist", To: "waiting", TargetTop: e.targetTop, ContextTop: e.contextTop})
	if err != nil || !bytes.Equal(got, want) {
		t.Fatalf("got %s want %s, err=%v", got, want, err)
	}
	e.targetTop = string([]byte{0xff})
	var bad catalog
	if err := bad.add(e, 1, maxNameBytes); err == nil {
		t.Fatal("invalid UTF-8 accepted")
	}
	// No false top name when only the first frame is unresolved.
	if got := topName(trace.MakeStack([]trace.StackFrame{{PC: 1}, {PC: 2, Func: "caller"}})); got != "" {
		t.Fatalf("inferred top name %q", got)
	}
}

func TestFlightRecorderOverlap(t *testing.T) {
	get := func(path string) []row {
		t.Helper()
		data, err := os.ReadFile(path)
		if err != nil {
			t.Fatal(err)
		}
		all := decode(t, data, true)
		var id string
		for _, e := range all.Edges {
			if e.Kind == "create" && e.TargetTop == "main.worker" {
				id = e.Target
				break
			}
		}
		if id == "" {
			t.Fatal("worker creation absent")
		}
		var edges []row
		for _, e := range all.Edges {
			if e.Target == id {
				edges = append(edges, e)
			}
		}
		return edges
	}
	first := get("testdata/flight/first.trace")
	second := get("testdata/flight/second.trace")
	if len(first) != 1 || len(second) != 2 || first[0] != second[0] ||
		second[1].Kind != "destroy" || second[1].Target != second[1].Context {
		t.Fatalf("overlapping edges first=%+v second=%+v", first, second)
	}
}

func BenchmarkConvertNativeTrace(b *testing.B) {
	paths := []struct{ name, path string }{{"short", "testdata/lifecycle.trace"}}
	if path := os.Getenv("EV_GO_GOROUTINE_TRACE"); path != "" {
		paths = append(paths, struct{ name, path string }{"dense", path})
	}
	for _, fixture := range paths {
		data, err := os.ReadFile(fixture.path)
		if err != nil {
			b.Fatal(err)
		}
		for _, functions := range []bool{false, true} {
			name := "plain"
			if functions {
				name = "functions"
			}
			b.Run(fixture.name+"/"+name, func(b *testing.B) {
				b.ReportAllocs()
				b.SetBytes(int64(len(data)))
				for range b.N {
					if err := convert(bytes.NewReader(data), io.Discard, functions, maxInput, maxEdges, maxNameBytes); err != nil {
						b.Fatal(err)
					}
				}
			})
		}
	}
}

type largeShortWriter struct{ direct bool }

func (w *largeShortWriter) Write(p []byte) (int, error) {
	if len(p) > 4096 {
		w.direct = true
		return 0, nil
	}
	return len(p), nil
}

func TestLargeEscapedRowShortWrite(t *testing.T) {
	var c catalog
	e := edge{kind: created, target: 42, actor: 1, from: trace.GoNotExist,
		to: trace.GoRunnable, targetTop: strings.Repeat("\x01", maxNameLength)}
	if err := c.add(e, 1, maxNameBytes); err != nil {
		t.Fatal(err)
	}
	w := &largeShortWriter{}
	if err := writeCatalog(w, &c); err != io.ErrShortWrite || !w.direct {
		t.Fatalf("direct large write err=%v, direct=%v", err, w.direct)
	}
}

func TestCompactNameColumns(t *testing.T) {
	var c catalog
	for i := range 30 {
		e := edge{kind: created, target: trace.GoID(i + 1), actor: 1,
			from: trace.GoNotExist, to: trace.GoRunnable}
		if i == 4 || i == 23 {
			e.targetTop = "worker"
		}
		if err := c.add(e, 30, maxNameBytes); err != nil {
			t.Fatal(err)
		}
	}
	// First block has a late first name. Second has no names at all
	// until the final row. Last block has no names.
	if len(c.blocks) != 3 || len(c.blocks[0].names) != 8 ||
		len(c.blocks[1].names) != 16 || c.blocks[2].names != nil {
		t.Fatal("name column presence/length differs")
	}
	var buf bytes.Buffer
	if err := writeCatalog(&buf, &c); err != nil {
		t.Fatal(err)
	}
	var got output
	if err := json.Unmarshal(buf.Bytes(), &got); err != nil {
		t.Fatal(err)
	}
	for i, e := range got.Edges {
		want := ""
		if i == 4 || i == 23 {
			want = "worker"
		}
		if e.Target != strconv.Itoa(i+1) || e.TargetTop != want {
			t.Fatalf("misaligned row %d: %+v", i, e)
		}
	}
}

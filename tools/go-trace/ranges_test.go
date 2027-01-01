package main

import (
	"bytes"
	"encoding/json"
	"errors"
	"io"
	"strings"
	"testing"

	"golang.org/x/exp/trace"
)

func TestRangeStoragePreservesOrderingAcrossBoundaries(t *testing.T) {
	const begin, end = trace.EventRegionBegin, trace.EventRegionEnd
	c := newConverter(options{syscalls: true})
	var want bytes.Buffer
	want.WriteString(header)
	record := func(e event) {
		t.Helper()
		e.PID = 1
		b, err := json.Marshal(e)
		if err != nil {
			t.Fatal(err)
		}
		want.WriteByte(',')
		want.Write(b)
	}
	accept := func(e trace.Event) {
		t.Helper()
		if err := c.accept(e); err != nil {
			t.Fatal(err)
		}
	}
	track := func(g trace.GoID) {
		t.Helper()
		if err := c.ensureTrack(g); err != nil {
			t.Fatal(err)
		}
		record(event{Phase: "M", G: g, Name: "thread_name", Args: threadNameArgs{Name: "Goroutine"}})
	}
	at := trace.Time(9_007_199_254_740_993)
	boundary := func(kind trace.EventKind, g trace.GoID, task trace.TaskID, name string, keep bool) {
		t.Helper()
		accept(region(t, kind, g, 1, at, task, name))
		if keep {
			if kind == begin {
				record(event{Phase: "B", G: g, Time: timestamp(at), Name: name, Category: "go.region", Args: regionArgs{TaskID: task}})
			} else {
				record(event{Phase: "E", G: g, Time: timestamp(at)})
			}
		}
		at++
	}
	complete := func(g trace.GoID, name string) {
		t.Helper()
		boundary(begin, g, 1, name, true)
		boundary(end, g, 1, name, true)
	}
	track(7)
	for range 2047 {
		complete(7, "before")
	}
	// One metadata event and 2047 pairs leave the unmatched parent's begin
	// at ordinal 4095, immediately before its complete child at ordinal 4096.
	if c.events.len() != 4095 {
		t.Fatalf("unexpected first boundary: %d", c.events.len())
	}
	boundary(begin, 7, 2, "cut-parent", false)
	complete(7, "retained-child <é>")
	for range 2046 {
		complete(7, "between")
	}
	track(8)
	// A pending syscall emits the state plus two stack frames at ordinals
	// 8191, 8192 and 8193. Drop all three at finish, across the boundary.
	if c.events.len() != 8191 {
		t.Fatalf("unexpected second boundary: %d", c.events.len())
	}
	accept(transition(t, at, 8, 8, trace.GoRunning, trace.GoSyscall, "pending-leaf", "pending-root"))
	at++
	if s := c.pending[8]; s.first != 8191 || s.depth != 3 {
		t.Fatalf("unexpected pending interval: %+v", s)
	}
	boundary(end, 9, 3, "already-open-before-snapshot", false)
	track(9)
	complete(9, "after")
	complete(7, "last-child")
	want.WriteString(footer)

	var out, diag bytes.Buffer
	if err := c.finish(&out, &diag); err != nil {
		t.Fatalf("%v: %s", err, &diag)
	}
	wantDiag := "go-trace: skipped incomplete regions (unmatched begins=1, unmatched ends=1)\n" +
		"go-trace: syscalls (unmatched entries=1, unmatched exits=0, complete without stack=0)\n"
	if diag.String() != wantDiag {
		t.Fatalf("diagnostics = %q, want %q", diag.String(), wantDiag)
	}
	if !bytes.Equal(out.Bytes(), want.Bytes()) {
		t.Fatalf("output differs from ordered complete event reference (got %d bytes, want %d)", out.Len(), want.Len())
	}
}

func TestRangeStorageNoCompleteIntervalsAcrossBoundary(t *testing.T) {
	c := newConverter(options{})
	var at trace.Time
	for _, g := range []trace.GoID{7, 8, 9, 10} {
		for range 1024 {
			at++
			if err := c.accept(region(t, trace.EventRegionBegin, g, 1, at, 1, "cut")); err != nil {
				t.Fatal(err)
			}
		}
	}
	// 4096 region starts and four track metadata events, all incomplete.
	if c.events.len() != 4100 {
		t.Fatalf("unexpected event count: %d", c.events.len())
	}
	var out, diag bytes.Buffer
	err := c.finish(&out, &diag)
	if err == nil || err.Error() != "no complete Go intervals" || out.Len() != 0 {
		t.Fatalf("error = %v, output length = %d", err, out.Len())
	}
	wantDiag := "go-trace: skipped incomplete regions (unmatched begins=4096, unmatched ends=0)\n"
	if diag.String() != wantDiag {
		t.Fatalf("diagnostics = %q, want %q", diag.String(), wantDiag)
	}
}

func (r *eventRanges) at(i int) eventRange {
	return r.block(i / eventRangeBlockSize)[i%eventRangeBlockSize]
}

func TestEventRangesDiscardKeepsOrdinals(t *testing.T) {
	var ranges eventRanges
	const size = eventRangeBlockSize
	const count = 2*size + 2
	for i := range count {
		ranges.append(eventRange{chunk: uint32(i), end: uint32(i + 1)})
	}
	if ranges.len() != count || len(ranges.first) != size || len(ranges.rest) != 2 || cap(ranges.rest[0]) != size || cap(ranges.rest[1]) != size {
		t.Fatalf("unexpected range storage: length=%d, first=%d, rest=%d", ranges.len(), len(ranges.first), len(ranges.rest))
	}
	ranges.discard(0, 1)
	ranges.discard(size-1, 3)
	ranges.discard(2*size-1, 3)
	for i := range count {
		want := eventRange{chunk: uint32(i), end: uint32(i + 1)}
		if i == 0 || (i >= size-1 && i < size+2) || i >= 2*size-1 {
			want = eventRange{}
		}
		if got := ranges.at(i); got != want {
			t.Fatalf("ordinal %d = %+v, want %+v", i, got, want)
		}
	}
	ranges.append(eventRange{chunk: 17, end: 1})
	if ranges.len() != count+1 || ranges.at(count) != (eventRange{chunk: 17, end: 1}) {
		t.Fatal("discarded ranges were reused")
	}
}

// A valid io.Writer that accepts exactly a specified prefix before failing.
// Its behavior depends on the byte position, not the converter's write sizes.
type prefixFailureWriter struct {
	buf       bytes.Buffer
	remaining int
	err       error
}

func (w *prefixFailureWriter) Write(p []byte) (int, error) {
	n := min(len(p), w.remaining)
	w.buf.Write(p[:n])
	w.remaining -= n
	if n < len(p) {
		return n, w.err
	}
	return n, nil
}

func TestFinishPreservesExactBytesAndWriterFailureAcrossSlabGaps(t *testing.T) {
	c := newConverter(options{})
	var want bytes.Buffer
	want.WriteString(header)
	for i, row := range []struct {
		phase, name string
		keep        bool
	}{
		{"B", "short", true},
		{"B", "discard within slab", false},
		{"E", "", true},
		{"B", strings.Repeat("long <é> ", 1024), true},
		{"E", "", true},
		{"B", "last", true},
		{"E", "", true},
		{"B", "discard at end", false},
	} {
		e := event{Phase: row.phase, PID: 1, G: 7, Name: row.name, Time: timestamp(trace.Time(i + 1))}
		data, err := json.Marshal(e)
		if err != nil {
			t.Fatal(err)
		}
		remaining := c.remaining
		if err := c.emit(e); err != nil {
			t.Fatal(err)
		}
		if c.remaining != remaining-len(data)-1 {
			t.Fatal("encoded event did not spend exactly its bytes plus one separator")
		}
		r := c.events.at(i)
		if r.start == 0 || c.chunks[r.chunk][r.start-1] != ',' {
			t.Fatalf("event range %d must have its paid separator before the payload", i)
		}
		if !bytes.Equal(c.chunks[r.chunk][r.start:r.end], data) {
			t.Fatalf("event range %d does not match standard JSON", i)
		}
		if row.keep {
			want.WriteByte(',')
			want.Write(data)
		} else {
			c.events.discard(i, 1)
		}
	}
	want.WriteString(footer)
	if len(c.chunks) < 2 {
		t.Fatal("fixture did not cross a slab boundary")
	}
	// The complete output and every valid failure prefix must be identical
	// regardless of buffering or grouping individual event writes.
	var out bytes.Buffer
	if err := c.finish(&out, io.Discard); err != nil || !bytes.Equal(out.Bytes(), want.Bytes()) {
		t.Fatalf("finish: %v, output bytes=%d want=%d", err, out.Len(), want.Len())
	}
	fail := errors.New("fixture writer failed")
	for _, offset := range []int{0, len(header), len(header) + 1, 4096, want.Len() - 1} {
		w := &prefixFailureWriter{remaining: offset, err: fail}
		if err := c.finish(w, io.Discard); !errors.Is(err, fail) {
			t.Fatalf("failure at offset %d: %v", offset, err)
		}
		if !bytes.Equal(w.buf.Bytes(), want.Bytes()[:offset]) {
			t.Fatalf("writer received the wrong prefix at offset %d: %d bytes", offset, w.buf.Len())
		}
	}
}

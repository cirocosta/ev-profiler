package main

import (
	"bytes"
	"crypto/sha256"
	"encoding/json"
	"fmt"
	"io"
	"math"
	"os"
	"strconv"
	"testing"

	"golang.org/x/exp/trace"
)

func attributes(a, b uint64) []trace.RangeAttribute {
	return []trace.RangeAttribute{{Name: "bytes swept", Value: trace.Uint64Value(a)}, {Name: "bytes reclaimed", Value: trace.Uint64Value(b)}}
}

func TestPairingByProcessor(t *testing.T) {
	var c catalog
	events := []struct {
		kind trace.EventKind
		proc trace.ProcID
		time trace.Time
	}{
		{trace.EventRangeActive, 0, 1},
		{trace.EventRangeBegin, 1, 2},
		{trace.EventRangeActive, 1, 3},
		{trace.EventRangeEnd, 0, 4},
		{trace.EventRangeEnd, 1, 5},
		{trace.EventRangeBegin, 0, 6},
		{trace.EventRangeBegin, 1, 7},
		{trace.EventRangeEnd, 1, 8},
	}
	for _, e := range events {
		if err := c.accept(e.kind, e.proc, e.time, attributes(8, 0), 10, 2); err != nil {
			t.Fatal(err)
		}
	}
	if len(c.ends) != 3 || c.ends[0].complete || c.ends[1] != (sweep{proc: 1, begin: 2, end: 5, swept: 8, complete: true}) || c.ends[2].begin != 7 || c.pending[0] != 6 || c.unmatchedEnds != 1 || c.activeWithoutBegin != 1 {
		t.Fatalf("unexpected catalog %#v", c)
	}
}

func TestMalformedAndLimitRanges(t *testing.T) {
	var c catalog
	accept := func(kind trace.EventKind, p trace.ProcID, ts trace.Time, a []trace.RangeAttribute) error {
		return c.accept(kind, p, ts, a, 1, 1)
	}
	if err := accept(trace.EventRangeBegin, 0, 2, nil); err != nil {
		t.Fatal(err)
	}
	for _, tc := range []struct {
		k  trace.EventKind
		p  trace.ProcID
		ts trace.Time
		a  []trace.RangeAttribute
	}{
		{trace.EventRangeBegin, 0, 3, nil},
		{trace.EventRangeBegin, 1, 3, nil},
		{trace.EventRangeEnd, 0, 1, attributes(2, 1)},
		{trace.EventRangeEnd, -1, 3, attributes(2, 1)},
		{trace.EventRangeEnd, 0, 3, nil},
		{trace.EventRangeEnd, 0, 3, append(attributes(2, 1), attributes(3, 1)...)},
		{trace.EventRangeEnd, 0, 3, []trace.RangeAttribute{{Name: "bytes swept", Value: trace.StringValue("2")}}},
		{trace.EventRangeEnd, 0, 3, []trace.RangeAttribute{{Name: "bogus", Value: trace.Uint64Value(2)}}},
	} {
		if err := accept(tc.k, tc.p, tc.ts, tc.a); err == nil {
			t.Fatalf("accepted %#v", tc)
		}
	}
	if err := accept(trace.EventRangeEnd, 0, 3, attributes(2, 1)); err != nil {
		t.Fatal(err)
	}
	if err := accept(trace.EventRangeEnd, 0, 4, attributes(2, 1)); err == nil {
		t.Fatal("end cap ignored")
	}
}

func TestNativeSweepsAndLimits(t *testing.T) {
	raw, err := os.ReadFile("testdata/assist.trace")
	if err != nil {
		t.Fatal(err)
	}
	var out bytes.Buffer
	if err := convert(bytes.NewReader(raw), &out, int64(len(raw)), 182, 2); err != nil {
		t.Fatal(err)
	}
	if !json.Valid(out.Bytes()) {
		t.Fatal("invalid catalog")
	}
	// Exact byte hash independently generated from native go tool trace -d=parsed.
	const want = "f8ac36bc84ebecd9835bd027d5a3025b5a1ecf0b4897ee69a49e934b7d152044"
	if got := fmt.Sprintf("%x", sha256.Sum256(out.Bytes())); got != want {
		t.Fatalf("native catalog hash %s", got)
	}
	for _, c := range []struct {
		input         []byte
		size          int64
		ends, pending int
	}{
		{raw, int64(len(raw) - 1), maxEnds, maxPending},
		{raw, maxInput, 181, maxPending},
		{raw, maxInput, maxEnds, 1},
		{raw[:len(raw)/2], maxInput, maxEnds, maxPending},
	} {
		var invalid bytes.Buffer
		if err := convert(bytes.NewReader(c.input), &invalid, c.size, c.ends, c.pending); err == nil || invalid.Len() != 0 {
			t.Fatalf("invalid input emitted output: %v, %d bytes", err, invalid.Len())
		}
	}
	var empty bytes.Buffer
	if err := convert(bytes.NewReader(raw[:16]), &empty, 16, 0, 0); err != nil || empty.String() != `{"schema":1,"unmatched_begins":0,"unmatched_ends":0,"active_without_begin":0,"ends":[]}`+"\n" {
		t.Fatalf("empty %s, %v", empty.String(), err)
	}
	if err := convert(bytes.NewReader(raw), shortWriter{}, maxInput, maxEnds, maxPending); err != io.ErrShortWrite {
		t.Fatalf("short writer error: %v", err)
	}
}

type shortWriter struct{}

func (shortWriter) Write(p []byte) (int, error) { return len(p) - 1, nil }

func TestExactSweepEncoding(t *testing.T) {
	var row [224]byte
	s := sweep{proc: math.MaxInt64, begin: math.MinInt64, end: math.MaxInt64, swept: math.MaxUint64, reclaimed: math.MaxUint64, complete: true}
	got := appendSweep(row[:0], s)
	const want = `{"proc":"9223372036854775807","begin_ns":"-9223372036854775808","end_ns":"9223372036854775807","bytes_swept":"18446744073709551615","bytes_reclaimed":"18446744073709551615"}`
	if string(got) != want || len(got)+1 > len(row) {
		t.Fatalf("unexpected %s", got)
	}
	s.complete = false
	if got := appendSweep(row[:0], s); !bytes.Contains(got, []byte(`"begin_ns":null`)) {
		t.Fatal(string(got))
	}
}

func BenchmarkSweepEncoding(b *testing.B) {
	var row [224]byte
	var sink []byte
	s := sweep{proc: 1, begin: 11485054194836160, end: 11485054194871232, swept: 3031040, reclaimed: 110912, complete: true}
	b.ReportAllocs()
	for b.Loop() {
		sink = appendSweep(row[:0], s)
	}
	if len(sink) == 0 {
		b.Fatal("empty")
	}
}

// The generic encoder is a benchmark reference, not a production path.
func BenchmarkSweepJSONMarshal(b *testing.B) {
	type row struct {
		Proc      string `json:"proc"`
		Begin     string `json:"begin_ns"`
		End       string `json:"end_ns"`
		Swept     string `json:"bytes_swept"`
		Reclaimed string `json:"bytes_reclaimed"`
	}
	s := sweep{proc: 1, begin: 11485054194836160, end: 11485054194871232, swept: 3031040, reclaimed: 110912, complete: true}
	b.ReportAllocs()
	for b.Loop() {
		got, err := json.Marshal(row{strconv.FormatInt(int64(s.proc), 10), strconv.FormatInt(int64(s.begin), 10), strconv.FormatInt(int64(s.end), 10), strconv.FormatUint(s.swept, 10), strconv.FormatUint(s.reclaimed, 10)})
		if err != nil || len(got) == 0 {
			b.Fatal(err)
		}
	}
}

func BenchmarkNativeSweepCatalog(b *testing.B) {
	path := os.Getenv("SWEEP_TRACE")
	if path == "" {
		path = "testdata/assist.trace"
	}
	raw, err := os.ReadFile(path)
	if err != nil {
		b.Fatal(err)
	}
	b.ReportAllocs()
	for b.Loop() {
		if err := convert(bytes.NewReader(raw), io.Discard, maxInput, maxEnds, maxPending); err != nil {
			b.Fatal(err)
		}
	}
}

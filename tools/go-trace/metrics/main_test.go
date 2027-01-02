package main

import (
	"bytes"
	"encoding/json"
	"io"
	"math"
	"os"
	"reflect"
	"strconv"
	"testing"

	"golang.org/x/exp/trace"
)

type point struct {
	Time  string `json:"trace_time_ns"`
	Name  string `json:"name"`
	Value string `json:"value"`
}

type catalog struct {
	Schema int     `json:"schema"`
	Points []point `json:"points"`
}

func decodeCatalog(t *testing.T, raw []byte) catalog {
	t.Helper()
	var got catalog
	if err := json.Unmarshal(raw, &got); err != nil {
		t.Fatal(err)
	}
	return got
}

func TestNativeMetricCatalog(t *testing.T) {
	for _, tc := range []struct {
		name  string
		count int
	}{
		{"cpu.trace", 75},
		{"flight/first.trace", 34},
		{"flight/second.trace", 63},
	} {
		t.Run(tc.name, func(t *testing.T) {
			raw, err := os.ReadFile("../samples/testdata/" + tc.name)
			if err != nil {
				t.Fatal(err)
			}
			reader, err := trace.NewReader(bytes.NewReader(raw))
			if err != nil {
				t.Fatal(err)
			}
			var want []point
			for {
				e, err := reader.ReadEvent()
				if err == io.EOF {
					break
				}
				if err != nil {
					t.Fatal(err)
				}
				if e.Kind() != trace.EventMetric {
					continue
				}
				m := e.Metric()
				want = append(want, point{strconv.FormatInt(int64(e.Time()), 10), m.Name, strconv.FormatUint(m.Value.Uint64(), 10)})
			}
			if len(want) != tc.count {
				t.Fatalf("native count %d, want %d", len(want), tc.count)
			}
			for _, selected := range []string{"", "/memory/classes/heap/objects:bytes", "/gc/heap/goal:bytes", "/sched/gomaxprocs:threads"} {
				var out bytes.Buffer
				if err := convert(bytes.NewReader(raw), &out, selected, maxInput, maxOutput, maxPoints); err != nil {
					t.Fatal(err)
				}
				var filtered []point
				for _, p := range want {
					if selected == "" || p.Name == selected {
						filtered = append(filtered, p)
					}
				}
				got := decodeCatalog(t, out.Bytes())
				if got.Schema != 1 || !reflect.DeepEqual(got.Points, filtered) {
					t.Fatalf("%s %s: got %d, want %d exact points", tc.name, selected, len(got.Points), len(filtered))
				}
			}
		})
	}
}

func TestExactPointEncoding(t *testing.T) {
	got := appendPoint(nil, trace.Time(math.MinInt64), "/gc/heap/goal:bytes", math.MaxUint64)
	const want = `{"trace_time_ns":"-9223372036854775808","name":"/gc/heap/goal:bytes","value":"18446744073709551615"}`
	if string(got) != want {
		t.Fatalf("got %s", got)
	}
}

func TestCatalogLimitsAndEarlyEOF(t *testing.T) {
	raw, err := os.ReadFile("../samples/testdata/flight/second.trace")
	if err != nil {
		t.Fatal(err)
	}
	var exact bytes.Buffer
	if err := convert(bytes.NewReader(raw), &exact, "", int64(len(raw)), maxOutput, 63); err != nil {
		t.Fatal(err)
	}
	var out bytes.Buffer
	if err := convert(bytes.NewReader(raw), &out, "", int64(len(raw)), exact.Len(), 63); err != nil || !bytes.Equal(out.Bytes(), exact.Bytes()) {
		t.Fatalf("exact byte limit rejected %v", err)
	}
	bad := append([]byte(nil), raw...)
	if bad[10813]&0x80 != 0 {
		t.Fatal("unexpected fixture byte")
	}
	bad[10813] |= 0x80
	for _, tc := range []struct {
		in             []byte
		metric         string
		input          int64
		output, points int
	}{
		{raw, "", int64(len(raw) - 1), maxOutput, maxPoints},
		{raw, "", maxInput, exact.Len() - 1, maxPoints},
		{raw, "", maxInput, maxOutput, 62},
		{raw, "/unknown", maxInput, maxOutput, maxPoints},
		{raw[:len(raw)/2], "", maxInput, maxOutput, maxPoints},
		{bad, "", maxInput, maxOutput, maxPoints},
		{bad, "/gc/heap/goal:bytes", maxInput, maxOutput, maxPoints},
	} {
		var out bytes.Buffer
		if err := convert(bytes.NewReader(tc.in), &out, tc.metric, tc.input, tc.output, tc.points); err == nil || out.Len() != 0 {
			t.Fatalf("failed to reject without output: %v %q", err, out.String())
		}
	}
}

func BenchmarkPointEncoding(b *testing.B) {
	var buf [160]byte
	var sink []byte
	b.ReportAllocs()
	for b.Loop() {
		sink = appendPoint(buf[:0], 11485054194350848, "/memory/classes/heap/objects:bytes", 2693960)
	}
	if len(sink) == 0 {
		b.Fatal("empty point")
	}
}

func BenchmarkPointJSONMarshal(b *testing.B) {
	var sink []byte
	b.ReportAllocs()
	for b.Loop() {
		var err error
		sink, err = json.Marshal(point{strconv.FormatInt(11485054194350848, 10), "/memory/classes/heap/objects:bytes", strconv.FormatUint(2693960, 10)})
		if err != nil {
			b.Fatal(err)
		}
	}
	if len(sink) == 0 {
		b.Fatal("empty point")
	}
}

// Read may return the final bytes and EOF together.
type dataEOF struct{ data []byte }

func (r *dataEOF) Read(p []byte) (int, error) {
	n := copy(p, r.data)
	r.data = r.data[n:]
	if len(r.data) == 0 {
		return n, io.EOF
	}
	return n, nil
}

func TestMetricCatalogEmptyAndFinalDataEOF(t *testing.T) {
	raw, err := os.ReadFile("../samples/testdata/flight/second.trace")
	if err != nil {
		t.Fatal(err)
	}
	for _, selected := range []string{"", "/gc/heap/goal:bytes"} {
		var empty bytes.Buffer
		// A header with no metric events is accepted by the pinned reader;
		// it does not establish that a capture was complete.
		if err := convert(bytes.NewReader(raw[:16]), &empty, selected, 16, len(header)+len(footer), 0); err != nil || empty.String() != header+footer {
			t.Fatalf("empty catalog %q: %v", empty.String(), err)
		}
		var normal, combined bytes.Buffer
		if err := convert(bytes.NewReader(raw), &normal, selected, maxInput, maxOutput, maxPoints); err != nil {
			t.Fatal(err)
		}
		if err := convert(&dataEOF{data: raw}, &combined, selected, maxInput, maxOutput, maxPoints); err != nil || !bytes.Equal(normal.Bytes(), combined.Bytes()) {
			t.Fatalf("data+EOF changed catalog %v", err)
		}
	}
}

func TestPointMaxWidthAndKnownNames(t *testing.T) {
	var row [160]byte
	for _, name := range []string{"/sched/gomaxprocs:threads", "/memory/classes/heap/objects:bytes", "/gc/heap/goal:bytes"} {
		if !knownMetric(name) {
			t.Fatal(name)
		}
		raw := appendPoint(row[:1], trace.Time(math.MinInt64), name, math.MaxUint64)
		if len(raw) > len(row) {
			t.Fatalf("fixed-name point exceeds scratch buffer: %d", len(raw))
		}
	}
	if knownMetric("not-a-metric") {
		t.Fatal("unknown metric accepted")
	}
}

type catalogWriter struct {
	bytes.Buffer
	writes int
	failAt int
	err    error
}

func (w *catalogWriter) Write(p []byte) (int, error) {
	w.writes++
	if w.writes == w.failAt {
		if w.err != nil {
			return 0, w.err
		}
		return len(p) - 1, nil
	}
	return w.Buffer.Write(p)
}

func TestCatalogChunkedOutputAndWriterErrors(t *testing.T) {
	raw, err := os.ReadFile("../samples/testdata/flight/second.trace")
	if err != nil {
		t.Fatal(err)
	}
	var normal catalogWriter
	if err := convert(bytes.NewReader(raw), &normal, "", maxInput, maxOutput, maxPoints); err != nil || normal.writes < 2 {
		t.Fatalf("expected multi-chunk output: %d writes, %v", normal.writes, err)
	}
	// The same native input at its exact encoded limit must not grow
	// beyond the limit or alter a byte at the chunk/footer boundary.
	var exact catalogWriter
	if err := convert(bytes.NewReader(raw), &exact, "", maxInput, normal.Len(), maxPoints); err != nil || !bytes.Equal(normal.Bytes(), exact.Bytes()) {
		t.Fatalf("exact-size output changed: %v", err)
	}
	for _, failAt := range []int{1, 2} {
		for _, failure := range []error{nil, io.ErrClosedPipe} {
			w := catalogWriter{failAt: failAt, err: failure}
			want := failure
			if want == nil {
				want = io.ErrShortWrite
			}
			if err := convert(bytes.NewReader(raw), &w, "", maxInput, maxOutput, maxPoints); err != want || w.writes != failAt {
				t.Fatalf("writer failure at %d: %v, writes=%d", failAt, err, w.writes)
			}
		}
	}
	// Even when earlier chunks exist, a later validation error cannot
	// publish them. Exercise both a point cap and encoded-byte cap.
	for _, caps := range [][2]int{{maxOutput, 62}, {normal.Len() - 1, maxPoints}} {
		var w catalogWriter
		if err := convert(bytes.NewReader(raw), &w, "", maxInput, caps[0], caps[1]); err == nil || w.writes != 0 {
			t.Fatalf("published invalid catalog: %v, writes=%d", err, w.writes)
		}
	}
}

func TestDecimalPointReference(t *testing.T) {
	// Cover every power-of-ten transition and both signed/unsigned limits,
	// plus a deterministic spread across the full 64-bit domain.
	boundaries := []uint64{0, 1, math.MaxInt64, 1 << 63, math.MaxUint64}
	for n := uint64(10); ; n *= 10 {
		boundaries = append(boundaries, n-1, n, n+1)
		if n > math.MaxUint64/10 {
			break
		}
	}
	check := func(n uint64) {
		t.Helper()
		for _, name := range []string{"/sched/gomaxprocs:threads", "/memory/classes/heap/objects:bytes", "/gc/heap/goal:bytes"} {
			want, err := json.Marshal(point{strconv.FormatInt(int64(n), 10), name, strconv.FormatUint(n, 10)})
			if err != nil {
				t.Fatal(err)
			}
			var scratch [160]byte
			out := appendPoint(scratch[:0], trace.Time(int64(n)), name, n)
			if !bytes.Equal(out, want) || pointSize(trace.Time(int64(n)), name, n) != len(want) {
				t.Fatalf("value %d: got %s, want %s", n, out, want)
			}
		}
	}
	for _, n := range boundaries {
		check(n)
	}
	n := uint64(0x123456789abcde)
	for i := 0; i < 10_000; i++ {
		n ^= n << 13
		n ^= n >> 7
		n ^= n << 17
		check(n)
		check(10_000_000_000_000_000 + n%90_000_000_000_000_000)
	}
}

// Ensure more than one full retained block and reuse of a full output buffer
// preserve reader order, duplicates, exact punctuation and writer errors.
func TestWriteCatalogAcrossBlocks(t *testing.T) {
	var blocks [][]retainedPoint
	var want []point
	for j := 0; j < 3; j++ {
		block := make([]retainedPoint, 0, maxBlock)
		for i := 0; i < maxBlock; i++ {
			kind := procsMetric + metricID(i%3)
			at := trace.Time(math.MinInt64 + int64(i))
			value := uint64(math.MaxUint64 - uint64(i))
			block = append(block, retainedPoint{at, value, kind})
			want = append(want, point{strconv.FormatInt(int64(at), 10), metricNames[kind], strconv.FormatUint(value, 10)})
		}
		blocks = append(blocks, block)
	}
	ref, err := json.Marshal(catalog{Schema: 1, Points: want})
	if err != nil {
		t.Fatal(err)
	}
	ref = append(ref, '\n')
	var out catalogWriter
	if err := writeCatalog(&out, blocks, len(ref)); err != nil || !bytes.Equal(out.Bytes(), ref) || out.writes < 9 {
		t.Fatalf("dense writer: %v (%d writes, %d/%d bytes)", err, out.writes, out.Len(), len(ref))
	}
	for _, failAt := range []int{1, 2, out.writes - 1, out.writes} {
		w := catalogWriter{failAt: failAt, err: io.ErrClosedPipe}
		if err := writeCatalog(&w, blocks, len(ref)); err != io.ErrClosedPipe || w.writes != failAt || !bytes.HasPrefix(ref, w.Bytes()) {
			t.Fatalf("dense writer failure at %d: %v, %d writes", failAt, err, w.writes)
		}
	}
}

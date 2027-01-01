package main

import (
	"bytes"
	"encoding/json"
	"io"
	"math"
	"os"
	"reflect"
	"testing"
	"time"

	"golang.org/x/exp/trace"
	runtimeTrace "runtime/trace"
)

func TestNativeSavedClockCatalog(t *testing.T) {
	firstFlight := anchor{1, "11491378729104576", "11491378729117120", "11491378729117103", "1798825571", 801724451}
	secondFlight := anchor{2, "11491379079259265", "11491379079247168", "11491379079247176", "1798825572", 151854526}
	for _, tc := range []struct {
		name string
		want catalog
	}{
		{"cpu.trace", catalog{1, 2, []anchor{{1, "11490472198995072", "11490472199009920", "11490472199009891", "1798824665", 271617240}}}},
		{"flight/first.trace", catalog{1, 2, []anchor{firstFlight}}},
		{"flight/second.trace", catalog{1, 3, []anchor{firstFlight, secondFlight}}},
	} {
		t.Run(tc.name, func(t *testing.T) {
			in, err := os.ReadFile("../samples/testdata/" + tc.name)
			if err != nil {
				t.Fatal(err)
			}
			var out bytes.Buffer
			if err = convert(bytes.NewReader(in), &out, maxBytes, maxAnchors); err != nil {
				t.Fatal(err)
			}
			var got catalog
			if err = json.Unmarshal(out.Bytes(), &got); err != nil {
				t.Fatal(err)
			}
			if !reflect.DeepEqual(got, tc.want) {
				t.Fatalf("got %+v want %+v", got, tc.want)
			}
		})
	}
}

func TestCatalogLimitsPublishNothing(t *testing.T) {
	in, err := os.ReadFile("../samples/testdata/flight/second.trace")
	if err != nil {
		t.Fatal(err)
	}
	var exact bytes.Buffer
	if err := convert(bytes.NewReader(in), &exact, int64(len(in)), 2); err != nil || exact.Len() == 0 {
		t.Fatalf("exact input/anchor limits rejected: %v", err)
	}
	for _, tc := range []struct {
		data        []byte
		inputLimit  int64
		anchorLimit int
	}{
		{in[:len(in)/2], maxBytes, maxAnchors},
		{in, int64(len(in)) - 1, maxAnchors},
		{in, maxBytes, 1},
	} {
		var out bytes.Buffer
		if err := convert(bytes.NewReader(tc.data), &out, tc.inputLimit, tc.anchorLimit); err == nil || out.Len() != 0 {
			t.Fatalf("limit failure err=%v output=%q", err, out.String())
		}
	}
}

// The second sync batch's wall seconds continuation bit consumes the
// nanosecond field. x/exp returns bare EOF before the stream has ended.
func TestCatalogRejectsEarlyReaderEOF(t *testing.T) {
	in, err := os.ReadFile("../samples/testdata/flight/second.trace")
	if err != nil {
		t.Fatal(err)
	}
	if in[10813]&0x80 != 0 {
		t.Fatal("unexpected fixture byte")
	}
	in[10813] |= 0x80
	for _, data := range [][]byte{in, in[:10818]} {
		var out bytes.Buffer
		if err := convert(bytes.NewReader(data), &out, maxBytes, maxAnchors); err == nil || out.Len() != 0 {
			t.Fatalf("early EOF accepted: %v %q", err, out.String())
		}
		if err := convert(&dataEOF{data: data}, &out, maxBytes, maxAnchors); err == nil || out.Len() != 0 {
			t.Fatalf("early EOF accepted with final data+EOF: %v %q", err, out.String())
		}
	}
}

// An io.Reader may return final data and EOF together. It is still valid
// for the consumer to decode all the data before clean EOF.
type dataEOF struct{ data []byte }

func (r *dataEOF) Read(p []byte) (int, error) {
	n := copy(p, r.data)
	r.data = r.data[n:]
	if len(r.data) == 0 {
		return n, io.EOF
	}
	return n, nil
}
func TestCatalogDataAndEOF(t *testing.T) {
	in, err := os.ReadFile("../samples/testdata/flight/second.trace")
	if err != nil {
		t.Fatal(err)
	}
	var ordinary, combined bytes.Buffer
	if err := convert(bytes.NewReader(in), &ordinary, maxBytes, maxAnchors); err != nil {
		t.Fatal(err)
	}
	if err := convert(&dataEOF{data: in}, &combined, maxBytes, maxAnchors); err != nil {
		t.Fatal(err)
	}
	if !bytes.Equal(ordinary.Bytes(), combined.Bytes()) {
		t.Fatal("data+EOF changed valid catalog")
	}
}

func TestCatalogNoAnchorsAndExactComponents(t *testing.T) {
	c := newCatalog()
	if err := c.addSync(1, 1, nil, maxAnchors); err != nil {
		t.Fatal(err)
	}
	raw, err := json.Marshal(c)
	if err != nil {
		t.Fatal(err)
	}
	if string(raw) != `{"schema":1,"sync_events":1,"clock_snapshots":[]}` {
		t.Fatal(string(raw))
	}
	// This exercises the metadata boundary, not an actual native clock.
	// Split seconds preserve wall time outside the signed int64 nanosecond era.
	wall := time.Date(9999, 12, 31, 23, 59, 59, 999999999, time.UTC)
	if err := c.addSync(2, trace.Time(math.MaxInt64), &trace.ClockSnapshot{Trace: trace.Time(math.MinInt64), Mono: math.MaxUint64, Wall: wall}, maxAnchors); err != nil {
		t.Fatal(err)
	}
	want := anchor{2, "9223372036854775807", "-9223372036854775808", "18446744073709551615", "253402300799", 999999999}
	if c.Anchors[0] != want {
		t.Fatalf("got %+v", c.Anchors[0])
	}
	// Wall time before the Unix epoch is preserved as split seconds+nanos.
	if err := c.addSync(3, 3, &trace.ClockSnapshot{Wall: time.Unix(-1, 123)}, maxAnchors); err != nil {
		t.Fatal(err)
	}
	if c.Anchors[1].WallUnixSeconds != "-1" || c.Anchors[1].WallNanosecond != 123 {
		t.Fatal(c.Anchors[1])
	}
	if err := c.addSync(4, 4, &trace.ClockSnapshot{Wall: time.Date(10000, 1, 1, 0, 0, 0, 0, time.UTC)}, maxAnchors); err == nil {
		t.Fatal("out-of-range decoded wall accepted")
	}
}

func TestNativeTraceWithoutCPUProfiling(t *testing.T) {
	var capture, out bytes.Buffer
	if err := runtimeTrace.Start(&capture); err != nil {
		t.Fatal(err)
	}
	runtimeTrace.Stop()
	if err := convert(bytes.NewReader(capture.Bytes()), &out, maxBytes, maxAnchors); err != nil {
		t.Fatal(err)
	}
	var got catalog
	if err := json.Unmarshal(out.Bytes(), &got); err != nil {
		t.Fatal(err)
	}
	if len(got.Anchors) == 0 || got.SyncEvents <= len(got.Anchors) {
		t.Fatalf("missing native anchors or final sync: %+v", got)
	}
}

func BenchmarkClockCatalog(b *testing.B) {
	fixtures := []struct{ name, path string }{{"short", "../samples/testdata/cpu.trace"}, {"flight", "../samples/testdata/flight/second.trace"}}
	if path := os.Getenv("EV_GO_CLOCK_TRACE"); path != "" {
		fixtures = append(fixtures, struct{ name, path string }{"native", path})
	}
	for _, fixture := range fixtures {
		data, err := os.ReadFile(fixture.path)
		if err != nil {
			b.Fatal(err)
		}
		b.Run(fixture.name, func(b *testing.B) {
			b.ReportAllocs()
			b.SetBytes(int64(len(data)))
			for range b.N {
				if err := convert(bytes.NewReader(data), io.Discard, maxBytes, maxAnchors); err != nil {
					b.Fatal(err)
				}
			}
		})
	}
}

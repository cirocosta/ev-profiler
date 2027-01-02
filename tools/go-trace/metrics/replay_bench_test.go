package main

import (
	"bytes"
	"crypto/sha256"
	"encoding/json"
	"hash"
	"io"
	"os"
	"strconv"

	"golang.org/x/exp/trace"
	"testing"
)

// BenchmarkNativeMetricCatalog replays a saved owned trace without including
// filesystem reads or an output bytes.Buffer in the measured allocations.
func BenchmarkNativeMetricCatalog(b *testing.B) {
	path := os.Getenv("EV_GO_METRIC_TRACE")
	if path == "" {
		b.Skip("set EV_GO_METRIC_TRACE to a saved owned Go trace")
	}
	raw, err := os.ReadFile(path)
	if err != nil {
		b.Fatal(err)
	}
	for _, tc := range []struct {
		name     string
		selected string
	}{
		{"all", ""},
		{"heap", "/memory/classes/heap/objects:bytes"},
	} {
		b.Run(tc.name, func(b *testing.B) {
			b.ReportAllocs()
			b.SetBytes(int64(len(raw)))
			for b.Loop() {
				if err := convert(bytes.NewReader(raw), io.Discard, tc.selected, maxInput, maxOutput, maxPoints); err != nil {
					b.Fatal(err)
				}
			}
		})
	}
}

type digestWriter struct {
	hash.Hash
	bytes, writes int
}

func (w *digestWriter) Write(p []byte) (int, error) {
	n, err := w.Hash.Write(p)
	w.bytes += n
	w.writes++
	return n, err
}

// This opt-in test exercises late failures after many full typed blocks
// have accumulated, without checking a large trace into the repository.
func TestNativeDenseMetricLimits(t *testing.T) {
	path := os.Getenv("EV_GO_METRIC_TRACE")
	if path == "" {
		t.Skip("set EV_GO_METRIC_TRACE to a saved owned dense Go trace")
	}
	raw, err := os.ReadFile(path)
	if err != nil {
		t.Fatal(err)
	}
	reader, err := trace.NewReader(bytes.NewReader(raw))
	if err != nil {
		t.Fatal(err)
	}
	ref := &digestWriter{Hash: sha256.New()}
	_, _ = io.WriteString(ref, header)
	count := 0
	for {
		event, err := reader.ReadEvent()
		if err == io.EOF {
			break
		}
		if err != nil {
			t.Fatal(err)
		}
		if event.Kind() != trace.EventMetric {
			continue
		}
		m := event.Metric()
		row, err := json.Marshal(point{strconv.FormatInt(int64(event.Time()), 10), m.Name, strconv.FormatUint(m.Value.Uint64(), 10)})
		if err != nil {
			t.Fatal(err)
		}
		if count > 0 {
			_, _ = io.WriteString(ref, ",")
		}
		_, _ = ref.Write(row)
		count++
	}
	_, _ = io.WriteString(ref, footer)
	if count <= maxBlock || count > maxPoints || ref.bytes > maxOutput {
		t.Fatalf("trace needs >%d points within product caps: %d points, %d bytes", maxBlock, count, ref.bytes)
	}
	actual := &digestWriter{Hash: sha256.New()}
	if err := convert(bytes.NewReader(raw), actual, "", int64(len(raw)), ref.bytes, count); err != nil ||
		ref.bytes != actual.bytes || !bytes.Equal(ref.Sum(nil), actual.Sum(nil)) {
		t.Fatalf("exact dense limits: %v, %d/%d bytes, %x/%x SHA", err, actual.bytes, ref.bytes, actual.Sum(nil), ref.Sum(nil))
	}
	for _, caps := range []struct {
		input          int64
		output, points int
	}{
		{int64(len(raw)) - 1, ref.bytes, count},
		{int64(len(raw)), ref.bytes - 1, count},
		{int64(len(raw)), ref.bytes, count - 1},
	} {
		out := &digestWriter{Hash: sha256.New()}
		if err := convert(bytes.NewReader(raw), out, "", caps.input, caps.output, caps.points); err == nil || out.writes != 0 {
			t.Fatalf("published invalid dense catalog with %+v: %v, %d writes", caps, err, out.writes)
		}
	}
	t.Logf("%d native points, %d bytes, SHA-256 %x; three late limits rejected before output", count, ref.bytes, ref.Sum(nil))
}

package main

import (
	"bytes"
	"io"
	"os"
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

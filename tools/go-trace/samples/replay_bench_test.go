package main

import (
	"bytes"
	"io"
	"os"
	"testing"
)

// A native replay benchmark, not CPU capture overhead. Keep the short saved
// trace as the default control; opt into a larger owned capture locally.
func BenchmarkConvertNativeTrace(b *testing.B) {
	paths := []struct{ name, path string }{
		{"short", "testdata/cpu.trace"},
		{"flight", "testdata/flight/second.trace"},
	}
	if path := os.Getenv("EV_GO_CPU_TRACE"); path != "" {
		paths = append(paths, struct{ name, path string }{"repeated", path})
	}
	if path := os.Getenv("EV_GO_CPU_TRACE_DISTINCT"); path != "" {
		paths = append(paths, struct{ name, path string }{"distinct", path})
	}
	for _, fixture := range paths {
		data, err := os.ReadFile(fixture.path)
		if err != nil {
			b.Fatal(err)
		}
		for _, source := range []bool{false, true} {
			name := "plain"
			if source {
				name = "source"
			}
			b.Run(fixture.name+"/"+name, func(b *testing.B) {
				b.ReportAllocs()
				b.SetBytes(int64(len(data)))
				for range b.N {
					if err := convert(bytes.NewReader(data), io.Discard, io.Discard, source); err != nil {
						b.Fatal(err)
					}
				}
			})
		}
	}
}

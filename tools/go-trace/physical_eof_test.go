package main

import (
	"bytes"
	"fmt"
	"io"
	"os"
	"strings"
	"testing"
)

func TestRegionConverterRejectsPrematureEOF(t *testing.T) {
	in, err := os.ReadFile("samples/testdata/flight/second.trace")
	if err != nil {
		t.Fatal(err)
	}
	if in[10813]&0x80 != 0 {
		t.Fatal("unexpected fixture")
	}
	in[10813] |= 0x80
	for _, opts := range []options{{}, {stw: true}, {gcAssists: true}, {syscalls: true, wakes: true, sourceLines: true}, {blocks: true, wakes: true, sourceLines: true}, {runnable: true, blocks: true, syscalls: true, sourceLines: true}} {
		for _, data := range [][]byte{in, in[:10818]} {
			var out, diag bytes.Buffer
			err := convert(bytes.NewReader(data), &out, &diag, opts)
			if err == nil || !strings.Contains(err.Error(), "before stream exhaustion") || out.Len() != 0 {
				t.Fatalf("opts %+v: err=%v stdout=%d", opts, err, out.Len())
			}
		}
	}
}

func BenchmarkSavedRegions(b *testing.B) {
	fixtures := []struct{ name, path string }{{"flight", "samples/testdata/flight/second.trace"}}
	if p := os.Getenv("EV_GO_REGION_TRACE"); p != "" {
		fixtures = append(fixtures, struct{ name, path string }{"large", p})
	}
	for _, fixture := range fixtures {
		data, err := os.ReadFile(fixture.path)
		if err != nil {
			b.Fatal(err)
		}
		for _, optional := range []bool{false, true} {
			b.Run(fmt.Sprintf("%s/runtime=%v", fixture.name, optional), func(b *testing.B) {
				b.ReportAllocs()
				b.SetBytes(int64(len(data)))
				for b.Loop() {
					if err := convert(bytes.NewReader(data), io.Discard, io.Discard, options{stw: optional, gcAssists: optional}); err != nil {
						b.Fatal(err)
					}
				}
			})
		}
	}
}

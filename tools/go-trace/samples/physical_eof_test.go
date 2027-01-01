package main

import (
	"bytes"
	"os"
	"strings"
	"testing"
)

func TestSampleExporterRejectsPrematureEOF(t *testing.T) {
	in, err := os.ReadFile("testdata/flight/second.trace")
	if err != nil {
		t.Fatal(err)
	}
	if in[10813]&0x80 != 0 {
		t.Fatal("unexpected fixture")
	}
	in[10813] |= 0x80
	for _, source := range []bool{false, true} {
		for _, data := range [][]byte{in, in[:10818]} {
			var out, diag bytes.Buffer
			err := convert(bytes.NewReader(data), &out, &diag, source)
			if err == nil || !strings.Contains(err.Error(), "before stream exhaustion") || out.Len() != 0 {
				t.Fatalf("source %v err=%v stdout=%d", source, err, out.Len())
			}
		}
	}
}

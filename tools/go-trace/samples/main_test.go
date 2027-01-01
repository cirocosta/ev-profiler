package main

import (
	"bytes"
	"crypto/sha256"
	"encoding/json"
	"fmt"
	"io"
	"os"
	"os/exec"
	runtimeTrace "runtime/trace"
	"strings"
	"testing"

	"golang.org/x/exp/trace"
)

// Uncached reference path for tests and encode-only benchmarks.
func (e *exporter) sample(m trace.ThreadID, g trace.GoID, at trace.Time, frames []trace.StackFrame) error {
	if err := e.sampleHeader(m, g, at); err != nil {
		return err
	}
	usable, err := e.sampleFrames(frames)
	if err != nil {
		return err
	}
	e.finishSample(usable)
	return nil
}

func TestExactSampleText(t *testing.T) {
	e := newExporter(true, maxBytes)
	frames := []trace.StackFrame{
		{PC: 0x123, Func: "pkg.work", File: "dir with space/source.go", Line: 17},
		{PC: 0x456, Func: "pkg.main"},
		{PC: 0x789}, // unresolved PC, not an invented name
	}
	if err := e.sample(42, 7, 11490472200008448, frames); err != nil {
		t.Fatal(err)
	}
	if err := e.sample(99, trace.NoGoroutine, 0, []trace.StackFrame{{}}); err != nil {
		t.Fatal(err)
	}
	var out bytes.Buffer
	if err := e.out.writeTo(&out); err != nil {
		t.Fatal(err)
	}
	want := "Go trace G=7 42 11490472.200008448: go.trace.cpu:\n" +
		"    123 pkg.work ([unknown])\n        dir with space/source.go:17\n" +
		"    456 pkg.main ([unknown])\n    789 [unknown] ([unknown])\n\n" +
		"Go trace G=unknown 99 0.000000000: go.trace.cpu:\n\n"
	if out.String() != want || e.samples != 2 || e.withStack != 1 || len(e.tracks) != 2 {
		t.Fatalf("got %q, samples=%d stack=%d tracks=%d", out.String(), e.samples, e.withStack, len(e.tracks))
	}
}

func TestRejectAmbiguousAndBoundedSamples(t *testing.T) {
	for _, name := range []string{"bad\nname", " bad", "bad\x00", "pkg.name+0x123", "f 1.2: z", "bad\xff", "bad\u2028x", "[unknown]", "??", "???", "[no stack]", strings.Repeat("a", maxLabel+1)} {
		e := newExporter(false, maxBytes)
		if err := e.sample(1, 1, 10, []trace.StackFrame{{PC: 1, Func: name}}); err == nil {
			t.Fatalf("accepted %q", name)
		}
	}
	for _, f := range []string{"#source.go", "file\npath", "dir 3.5: source.go", "file\xff"} {
		e := newExporter(true, maxBytes)
		if err := e.sample(1, 1, 10, []trace.StackFrame{{PC: 1, Func: "valid", File: f, Line: 1}}); err == nil {
			t.Fatalf("accepted source %q", f)
		}
	}
	for _, id := range []track{{m: -1, g: 1}, {m: 1, g: -2}} {
		e := newExporter(false, maxBytes)
		if err := e.sample(id.m, id.g, 0, []trace.StackFrame{{PC: 1, Func: "valid"}}); err == nil {
			t.Fatal("accepted unrepresentable context")
		}
	}
	e := newExporter(false, maxBytes)
	if err := e.sample(1, 1, -1, []trace.StackFrame{{PC: 1, Func: "valid"}}); err == nil {
		t.Fatal("accepted negative time")
	}
	e = newExporter(false, 32)
	if err := e.sample(1, 1, 0, []trace.StackFrame{{PC: 1, Func: "valid"}}); err == nil {
		t.Fatal("accepted excess output")
	}
	e = newExporter(false, maxBytes)
	frames := make([]trace.StackFrame, maxDepth+1)
	if err := e.sample(1, 1, 0, frames); err == nil {
		t.Fatal("accepted excessive stack depth")
	}
	e = newExporter(false, maxBytes)
	e.samples = maxSamples
	if err := e.sample(1, 1, 0, frames[:1]); err == nil {
		t.Fatal("accepted excess samples")
	}
	e = newExporter(false, maxBytes)
	for i := range maxTracks {
		e.tracks[track{m: trace.ThreadID(i), g: 1}] = struct{}{}
	}
	if err := e.sample(maxTracks, 1, 0, frames[:1]); err == nil {
		t.Fatal("accepted excess tracks")
	}
}

func TestNativeSavedTrace(t *testing.T) {
	traceBytes, err := os.ReadFile("testdata/cpu.trace")
	if err != nil {
		t.Fatal(err)
	}
	for _, tc := range []struct {
		source bool
		hash   string
	}{
		{true, "aa4e654ca747a31e8c5004dec5b5f5e35b6b858e68a942d266f31c2060b73ea4"},
		{false, "12ecf5362b77c0893e87b47b52fffa250e696ec326af14a7e5823f7fd7524556"},
	} {
		var out, diag bytes.Buffer
		if err := convert(bytes.NewReader(traceBytes), &out, &diag, tc.source); err != nil {
			t.Fatal(err)
		}
		if got := fmt.Sprintf("%x", sha256.Sum256(out.Bytes())); got != tc.hash {
			t.Fatalf("source=%v: output checksum %s", tc.source, got)
		}
		if diag.Len() != 0 || strings.Count(out.String(), ": go.trace.cpu:\n") != 110 {
			t.Fatalf("wrong native output: %s", diag.String())
		}
		if !tc.source && strings.Contains(out.String(), "./main.go:") {
			t.Fatal("source path leaked without opt-in")
		}
		if cli := os.Getenv("EV_PROFILER"); cli != "" {
			query := func(args ...string) []byte {
				t.Helper()
				cmd := exec.Command(cli, args...)
				cmd.Stdin = bytes.NewReader(out.Bytes())
				raw, err := cmd.CombinedOutput()
				if err != nil {
					t.Fatalf("CLI: %v %s", err, raw)
				}
				return raw
			}
			raw := query("summary", "-", "--format", "perf-script", "--track", "all", "--json")
			var result struct {
				Recording struct {
					Origin string `json:"origin_ns"`
					Tracks []struct {
						Name              string
						Weight            uint64
						TID               int64
						PID               *int64
						Unit, Kind, Event string
					}
				}
				Selection struct{ Weight uint64 }
			}
			if err = json.Unmarshal(raw, &result); err != nil {
				t.Fatal(err)
			}
			if result.Recording.Origin != "11490472200008448" || result.Selection.Weight != 110 || len(result.Recording.Tracks) != 4 {
				t.Fatalf("wrong summary %s", raw)
			}
			type expectedTrack struct {
				weight uint64
				tid    int64
			}
			weights := map[string]expectedTrack{
				"Go trace G=12 1184231  go.trace.cpu": {43, 1184231},
				"Go trace G=11 1184229  go.trace.cpu": {43, 1184229},
				"Go trace G=12 1184229  go.trace.cpu": {12, 1184229},
				"Go trace G=11 1184231  go.trace.cpu": {12, 1184231},
			}
			for _, tr := range result.Recording.Tracks {
				want, ok := weights[tr.Name]
				if !ok || want.weight != tr.Weight || tr.TID != want.tid || tr.PID != nil || tr.Unit != "samples" || tr.Kind != "points" || tr.Event != "go.trace.cpu" {
					t.Fatalf("wrong track %+v", tr)
				}
				delete(weights, tr.Name)
			}
			// Two samples from separate threads have timestamps only 512 ns apart.
			// The usual 1 us quantization would collapse these selections.
			for _, tc := range []struct {
				selector, window string
				weight           uint64
			}{
				{"all", "0ns..1ns", 1},
				{"all", "512ns..513ns", 1},
				{"all", "1000000ns..1000001ns", 0},
				{"prefix:Go trace G=12 ", "0ns..", 55},
			} {
				raw = query("top", "-", "--format", "perf-script", "--track", tc.selector, "--range", tc.window, "--json")
				var selected struct{ Selection struct{ Weight uint64 } }
				if err := json.Unmarshal(raw, &selected); err != nil || selected.Selection.Weight != tc.weight {
					t.Fatalf("wrong clock selection %s", raw)
				}
			}
			if tc.source {
				raw = query("top", "-", "--format", "perf-script", "--track", "all", "--by", "observed-line", "--limit", "0", "--json")
				var grouped struct {
					Groups struct {
						Rows []struct {
							Name string
							Line uint64
							Own  uint64
						}
					}
				}
				if err := json.Unmarshal(raw, &grouped); err != nil {
					t.Fatal(err)
				}
				own := map[string]uint64{}
				for _, row := range grouped.Groups.Rows {
					if row.Own != 0 {
						own[fmt.Sprintf("%s:%d", row.Name, row.Line)] = row.Own
					}
				}
				for label, want := range map[string]uint64{"./main.go:21": 36, "./main.go:20": 30, "./main.go:19": 24, "./main.go:18": 19, "runtime/time.go:29": 1} {
					if own[label] != want {
						t.Fatalf("source own weight %s = %d, want %d", label, own[label], want)
					}
					delete(own, label)
				}
				if len(own) != 0 {
					t.Fatalf("unexpected own source weights: %v", own)
				}
			}
		}
	}
	var out bytes.Buffer
	if err := convert(bytes.NewReader(traceBytes[:len(traceBytes)/2]), &out, io.Discard, false); err == nil || out.Len() != 0 {
		t.Fatalf("cut trace returned %v with %d bytes", err, out.Len())
	}
}

func TestNoCPUSamples(t *testing.T) {
	var capture, out bytes.Buffer
	if err := runtimeTrace.Start(&capture); err != nil {
		t.Fatal(err)
	}
	runtimeTrace.Stop()
	if err := convert(bytes.NewReader(capture.Bytes()), &out, io.Discard, false); err == nil || out.Len() != 0 {
		t.Fatalf("empty sample trace returned %v, %d bytes", err, out.Len())
	}
}

func BenchmarkEncodeSamples(b *testing.B) {
	frames := make([]trace.StackFrame, 8)
	for i := range frames {
		frames[i] = trace.StackFrame{PC: uint64(i + 1), Func: "example.worker", File: "example/worker.go", Line: uint64(i + 1)}
	}
	for _, source := range []bool{false, true} {
		b.Run(fmt.Sprint(source), func(b *testing.B) {
			b.ReportAllocs()
			for range b.N {
				e := newExporter(source, maxBytes)
				for i := range 100_000 {
					if err := e.sample(33, 7, trace.Time(i)*10_000_000, frames); err != nil {
						b.Fatal(err)
					}
				}
				if err := e.out.writeTo(io.Discard); err != nil {
					b.Fatal(err)
				}
				b.SetBytes(int64(e.out.used))
			}
		})
	}
}

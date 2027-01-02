package main

import (
	"bytes"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"os"
	"os/exec"
	"testing"

	"golang.org/x/exp/trace"
)

// Freeze a real capture, not a timing-sensitive assertion about a fresh run.
// The native reader supplies the independent region and sample observations.
func TestRegionCPUCorrelation(t *testing.T) {
	raw, err := os.ReadFile("testdata/correlate/cpu.trace")
	if err != nil {
		t.Fatal(err)
	}
	reader, err := trace.NewReader(bytes.NewReader(raw))
	if err != nil {
		t.Fatal(err)
	}
	type point struct {
		g  trace.GoID
		at trace.Time
	}
	var points []point
	var begin, end trace.Time
	var actor trace.GoID
	var begins, ends int
	for {
		ev, err := reader.ReadEvent()
		if errors.Is(err, io.EOF) {
			break
		}
		if err != nil {
			t.Fatal(err)
		}
		switch ev.Kind() {
		case trace.EventRegionBegin:
			if ev.Region().Type == "selected" {
				begins++
				begin, actor = ev.Time(), ev.Goroutine()
			}
		case trace.EventRegionEnd:
			if ev.Region().Type == "selected" {
				ends++
				end = ev.Time()
				if ev.Goroutine() != actor {
					t.Fatal("region actor changed")
				}
			}
		case trace.EventStackSample:
			points = append(points, point{ev.Goroutine(), ev.Time()})
		}
	}
	if begins != 1 || ends != 1 || actor != 1 || begin != 11529226683972672 || end != 11529227083978880 {
		t.Fatalf("unexpected native boundary %d/%d G=%d %d..%d", begins, ends, actor, begin, end)
	}
	counts := [4]uint64{}
	for _, p := range points {
		inside := begin <= p.at && p.at < end
		counts[0]++
		if inside {
			counts[1]++
		}
		if p.g == actor {
			counts[2]++
			if inside {
				counts[3]++
			}
		}
	}
	if counts != [4]uint64{150, 80, 81, 41} {
		t.Fatalf("native counts: %v", counts)
	}
	var out, diag bytes.Buffer
	if err := convert(bytes.NewReader(raw), &out, &diag, true); err != nil {
		t.Fatal(err)
	}
	if diag.Len() != 0 {
		t.Fatalf("unexpected diagnostics: %s", diag.String())
	}
	if cli := os.Getenv("EV_PROFILER"); cli != "" {
		query := func(track, scope string) (uint64, string) {
			t.Helper()
			args := []string{"top", "-", "--format", "perf-script", "--track", track, "--json"}
			if scope != "" {
				args = append(args, "--range", scope)
			}
			cmd := exec.Command(cli, args...)
			cmd.Stdin = bytes.NewReader(out.Bytes())
			result, err := cmd.CombinedOutput()
			if err != nil {
				t.Fatalf("CLI: %v: %s", err, result)
			}
			var got struct {
				Recording struct {
					Origin string `json:"origin_ns"`
				}
				Selection struct {
					Weight uint64
					Unit   string
				}
			}
			if err := json.Unmarshal(result, &got); err != nil {
				t.Fatal(err)
			}
			if got.Selection.Unit != "samples" {
				t.Fatalf("unit %q", got.Selection.Unit)
			}
			return got.Selection.Weight, got.Recording.Origin
		}
		origin := points[0].at
		scope := fmt.Sprintf("%dns..%dns", begin-origin, end-origin)
		prefix := fmt.Sprintf("prefix:Go trace G=%d ", actor)
		cases := [][2]string{{"all", ""}, {"all", scope}, {prefix, ""}, {prefix, scope}}
		for i, c := range cases {
			got, at := query(c[0], c[1])
			if got != counts[i] || at != fmt.Sprint(origin) {
				t.Fatalf("query %v: got %d origin %s", c, got, at)
			}
		}
	}
}

package main

import (
	"bytes"
	"crypto/sha256"
	"encoding/json"
	"fmt"
	"os"
	"os/exec"
	"strings"
	"testing"
)

// The saved snapshots are overlapping windows of the same recorder, not
// independent captures. This test is deterministic; it never relies on the
// host CPU sampler delivering a fixed number of samples in a live run.
func TestFlightRecorderCPUOverlap(t *testing.T) {
	for _, source := range []bool{false, true} {
		t.Run(fmt.Sprint(source), func(t *testing.T) {
			var snapshots [2][]byte
			hashes := [2]string{"268fe5ad5197ac23d1a9c8e5cf922fb82efa9458a337895a338e2bb294d0d0a6", "13c152497cf4ad99a59ed5f4e18f679a6a7a18d91e648dc19452aaf21c24896a"}
			if source {
				hashes = [2]string{"b60b29d21acca76f8d1665e1a97dceed35269375b6522f3f24fb7b00cde38b52", "14de94537b817715c4e6412545440cfb6f36b42486d22f16f76a0dd90a4652d1"}
			}
			for i, name := range []string{"first", "second"} {
				in, err := os.ReadFile("testdata/flight/" + name + ".trace")
				if err != nil {
					t.Fatal(err)
				}
				var out, diag bytes.Buffer
				if err := convert(bytes.NewReader(in), &out, &diag, source); err != nil {
					t.Fatal(err)
				}
				if got := fmt.Sprintf("%x", sha256.Sum256(out.Bytes())); got != hashes[i] {
					t.Fatalf("%s: unexpected export checksum %s", name, got)
				}
				if got := strings.Count(out.String(), ": go.trace.cpu:\n"); got != 35*(i+1) || diag.Len() != 0 {
					t.Fatalf("%s: got %d observations, diagnostic %q", name, got, diag.String())
				}
				snapshots[i] = out.Bytes()
			}
			if !bytes.HasPrefix(snapshots[1], snapshots[0]) {
				t.Fatal("second snapshot does not contain the exact first snapshot")
			}
			if cli := os.Getenv("EV_PROFILER"); cli != "" {
				query := func(input []byte, args ...string) (uint64, string) {
					t.Helper()
					cmd := exec.Command(cli, args...)
					cmd.Stdin = bytes.NewReader(input)
					raw, err := cmd.CombinedOutput()
					if err != nil {
						t.Fatalf("CLI: %v %s", err, raw)
					}
					var got struct {
						Recording struct {
							Origin string `json:"origin_ns"`
						}
						Selection struct{ Weight uint64 }
					}
					if err := json.Unmarshal(raw, &got); err != nil {
						t.Fatal(err)
					}
					return got.Selection.Weight, got.Recording.Origin
				}
				const origin = "11491378735007104"
				for i, snapshot := range snapshots {
					weight, at := query(snapshot, "summary", "-", "--format", "perf-script", "--track", "all", "--json")
					if weight != uint64(35*(i+1)) || at != origin {
						t.Fatalf("snapshot %d: weight %d origin %s", i, weight, at)
					}
				}
				// A half-open range after the last earlier point selects the
				// 35 newer observations in this particular saved snapshot.
				weight, at := query(snapshots[1], "top", "-", "--format", "perf-script", "--track", "all", "--range", "339995649ns..", "--json")
				if weight != 35 || at != origin {
					t.Fatalf("newer observations: weight %d origin %s", weight, at)
				}
			}
		})
	}
}

package main

import (
	"encoding/json"
	"errors"
	"flag"
	"fmt"
	"io"
	"os"
	"strconv"

	"github.com/cirocosta/ev-profiler/tools/go-trace/internal/traceinput"
	"golang.org/x/exp/trace"
)

const (
	maxBytes   = 256 << 20
	maxAnchors = 8192
)

// All clock components that may exceed JSON's exact integer range are
// decimal strings. Wall seconds and nanoseconds remain split, so a
// wall-clock value is never multiplied into an overflowing int64.
type anchor struct {
	Sync            int    `json:"sync"`
	SyncTimeNS      string `json:"sync_time_ns"`
	TraceNS         string `json:"trace_ns"`
	MonotonicNS     string `json:"monotonic_ns"`
	WallUnixSeconds string `json:"wall_unix_seconds"`
	WallNanosecond  int    `json:"wall_nanosecond"`
}

type catalog struct {
	Schema     int      `json:"schema"`
	SyncEvents int      `json:"sync_events"`
	Anchors    []anchor `json:"clock_snapshots"`
}

func newCatalog() catalog {
	return catalog{Schema: 1, Anchors: []anchor{}}
}

func (c *catalog) addSync(n int, at trace.Time, snapshot *trace.ClockSnapshot, limit int) error {
	c.SyncEvents++
	if snapshot == nil {
		return nil
	}
	if len(c.Anchors) >= limit {
		return errors.New("too many recorded clock snapshots")
	}
	// time.Time's Unix representation is well-defined for this bounded
	// calendar range. Compare in UTC regardless of the host timezone.
	wall := snapshot.Wall.UTC()
	if wall.Year() < 1 || wall.Year() > 9999 {
		return errors.New("decoded wall clock outside years 1..9999")
	}
	c.Anchors = append(c.Anchors, anchor{
		Sync:            n,
		SyncTimeNS:      strconv.FormatInt(int64(at), 10),
		TraceNS:         strconv.FormatInt(int64(snapshot.Trace), 10),
		MonotonicNS:     strconv.FormatUint(snapshot.Mono, 10),
		WallUnixSeconds: strconv.FormatInt(wall.Unix(), 10),
		WallNanosecond:  wall.Nanosecond(),
	})
	return nil
}

// Validate the saved recording to EOF before publishing any metadata.
func convert(in io.Reader, out io.Writer, inputLimit int64, anchorLimit int) error {
	input, reader, err := traceinput.Open(in, inputLimit)
	if err != nil {
		return err
	}
	result := newCatalog()
	for {
		event, err := reader.ReadEvent()
		if input.N == 0 {
			return errors.New("Go trace exceeds input byte limit")
		}
		if err == io.EOF {
			if err := input.CheckEOF(); err != nil {
				return err
			}
			break
		}
		if err != nil {
			return err
		}
		if event.Kind() != trace.EventSync {
			continue
		}
		sync := event.Sync()
		if err := result.addSync(sync.N, event.Time(), sync.ClockSnapshot, anchorLimit); err != nil {
			return err
		}
	}
	enc := json.NewEncoder(out)
	enc.SetIndent("", "  ")
	return enc.Encode(result)
}

func main() {
	flag.Usage = func() { fmt.Fprintln(os.Stderr, "usage: go-trace clocks < input.trace > clocks.json") }
	flag.Parse()
	if flag.NArg() != 0 {
		flag.Usage()
		os.Exit(2)
	}
	if err := convert(os.Stdin, os.Stdout, maxBytes, maxAnchors); err != nil {
		fmt.Fprintln(os.Stderr, "go-trace clocks:", err)
		os.Exit(1)
	}
}

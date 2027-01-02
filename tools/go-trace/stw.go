package main

import (
	"errors"
	"fmt"
	"io"
	"strings"

	"github.com/cirocosta/ev-profiler/tools/go-trace/internal/traceinput"
	"golang.org/x/exp/trace"
)

// Real converted goroutines have nonnegative IDs. The negative synthetic
// track has no real goroutine identity and represents the global STW range.
const stwTrack = trace.NoGoroutine

type stwRanges struct {
	active        bool
	name          string
	actor         trace.GoID
	start         trace.Time
	index         int
	unmatchedEnds int
}

// Keep the optional range state and processing separate from ordinary regions.
type runtimeRangeConverter struct {
	*converter
	stw     stwRanges
	assists assistRanges
	gcMark  gcMarkRanges
}

func (c *runtimeRangeConverter) accept(e trace.Event) error {
	kind := e.Kind()
	if kind != trace.EventRangeBegin && kind != trace.EventRangeEnd && kind != trace.EventRangeActive {
		return c.converter.accept(e)
	}
	r := e.Range()
	if c.opts.gcMark && r.Name == gcMarkName {
		return c.acceptGCMark(e, r)
	}
	if c.opts.gcAssists && r.Name == "GC mark assist" {
		return c.acceptAssist(e, r)
	}
	if c.opts.stw && kind != trace.EventRangeActive {
		return c.acceptSTW(e, r)
	}
	return nil
}

func (c *runtimeRangeConverter) acceptSTW(e trace.Event, r trace.Range) error {
	// The trace reader also emits concurrent GC, per-P sweep and mark
	// assist ranges. None of those is a stop-the-world interval.
	if !strings.HasPrefix(r.Name, "stop-the-world (") || !strings.HasSuffix(r.Name, ")") {
		return nil
	}
	if r.Scope.Kind != trace.ResourceGoroutine || r.Scope.Goroutine() < 0 || e.Time() < 0 {
		return errors.New("invalid stop-the-world scope or timestamp")
	}
	s := &c.stw
	actor := r.Scope.Goroutine()
	if e.Kind() == trace.EventRangeBegin {
		if s.active {
			return errors.New("overlapping stop-the-world ranges")
		}
		if err := c.ensureRuntimeTrack(stwTrack, "Go stop-the-world"); err != nil {
			return err
		}
		if err := c.prepare(stwTrack, 1); err != nil {
			return err
		}
		index := c.events.len()
		if err := c.emit(event{
			Phase: "B", G: stwTrack, Time: timestamp(e.Time()), Name: r.Name, Category: "go.stw",
		}); err != nil {
			return err
		}
		s.active, s.name, s.actor, s.start, s.index = true, r.Name, actor, e.Time(), index
		return nil
	}
	if !s.active {
		s.unmatchedEnds++
		return nil
	}
	if s.actor != actor || s.name != r.Name || e.Time() < s.start {
		return errors.New("mismatched stop-the-world range end")
	}
	if err := c.emit(event{Phase: "E", G: stwTrack, Time: timestamp(e.Time())}); err != nil {
		return err
	}
	*s = stwRanges{unmatchedEnds: s.unmatchedEnds}
	return nil
}

// Register each dedicated runtime track once; ordinary goroutine tracks
// keep their existing constructor and metadata. The shared prepare/emit path then
// charges every range and encoded byte against the existing budgets.
func (c *runtimeRangeConverter) ensureRuntimeTrack(track trace.GoID, label string) error {
	if _, seen := c.open[track]; seen {
		return nil
	}
	if len(c.open) == maxTracks {
		return errors.New("more than 8192 goroutine tracks")
	}
	c.open[track] = nil
	return c.emit(event{
		Phase: "M", G: track, Name: "thread_name", Args: threadNameArgs{Name: label},
	})
}

func (c *runtimeRangeConverter) finish(out, diag io.Writer) error {
	s := &c.stw
	unmatched := 0
	if s.active {
		c.events.discard(s.index, 1)
		unmatched = 1
	}
	if unmatched != 0 || s.unmatchedEnds != 0 {
		fmt.Fprintf(diag, "go-trace: skipped incomplete stop-the-world ranges (unmatched begins=%d, unmatched ends=%d)\n", unmatched, s.unmatchedEnds)
	}
	c.finishAssists(diag)
	c.finishGCMark(diag)
	return c.converter.finish(out, diag)
}

// Select the optional loop once. Keep ordinary iteration and converter
// dispatch unchanged; the same input cap and error precedence apply.
func convertRuntimeRanges(input *traceinput.Input, r *trace.Reader, base *converter, out, diag io.Writer) error {
	c := runtimeRangeConverter{converter: base}
	for {
		e, err := r.ReadEvent()
		if input.N == 0 {
			return errors.New("Go trace exceeds 256 MiB")
		}
		if err == io.EOF {
			if err := input.CheckEOF(); err != nil {
				return err
			}
			return c.finish(out, diag)
		}
		if err != nil {
			return err
		}
		if err := c.accept(e); err != nil {
			return err
		}
	}
}

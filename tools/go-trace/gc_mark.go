package main

import (
	"errors"
	"fmt"
	"io"
	"math"

	"golang.org/x/exp/trace"
)

// This lane has no goroutine identity. When enabled alongside mark assists,
// explicitly reject a reserved-ID collision rather than merging two lanes.
const gcMarkTrack = trace.GoID(math.MinInt64)
const gcMarkName = "GC concurrent mark phase"

type gcMarkRanges struct {
	active             bool
	start              trace.Time
	index              int
	unmatchedEnds      int
	activeWithoutBegin int
}

func (c *runtimeRangeConverter) acceptGCMark(e trace.Event, r trace.Range) error {
	if r.Scope.Kind != trace.ResourceNone || e.Time() < 0 {
		return errors.New("invalid GC concurrent mark scope or timestamp")
	}
	s := &c.gcMark
	switch e.Kind() {
	case trace.EventRangeActive:
		if !s.active {
			s.activeWithoutBegin++
		}
	case trace.EventRangeBegin:
		if s.active {
			return errors.New("overlapping GC concurrent mark ranges")
		}
		if err := c.ensureRuntimeTrack(gcMarkTrack, "Go GC concurrent mark"); err != nil {
			return err
		}
		if err := c.prepare(gcMarkTrack, 1); err != nil {
			return err
		}
		index := c.events.len()
		if err := c.emit(event{Phase: "B", G: gcMarkTrack, Time: timestamp(e.Time()), Name: gcMarkName, Category: "go.gc-mark"}); err != nil {
			return err
		}
		s.active, s.start, s.index = true, e.Time(), index
	case trace.EventRangeEnd:
		if !s.active {
			s.unmatchedEnds++
			return nil
		}
		if e.Time() < s.start {
			return errors.New("reversed GC concurrent mark range")
		}
		if err := c.emit(event{Phase: "E", G: gcMarkTrack, Time: timestamp(e.Time())}); err != nil {
			return err
		}
		s.active = false
	}
	return nil
}

func (c *runtimeRangeConverter) finishGCMark(diag io.Writer) {
	s := &c.gcMark
	unmatched := 0
	if s.active {
		c.events.discard(s.index, 1)
		unmatched = 1
	}
	if unmatched != 0 || s.unmatchedEnds != 0 || s.activeWithoutBegin != 0 {
		fmt.Fprintf(diag, "go-trace: skipped incomplete GC concurrent mark ranges (unmatched begins=%d, unmatched ends=%d, active events without begin=%d)\n", unmatched, s.unmatchedEnds, s.activeWithoutBegin)
	}
}

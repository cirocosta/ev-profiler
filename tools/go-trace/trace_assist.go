package main

import (
	"errors"
	"fmt"
	"io"
	"math"

	"golang.org/x/exp/trace"
)

type assistRange struct {
	start trace.Time
	index int
}

type assistRanges struct {
	pending            map[trace.GoID]assistRange
	activeWithoutBegin int
	unmatchedEnds      int
}

// Synthetic IDs below -1 keep assists distinct from both STW and the real
// goroutine lanes. Retain the recorded actor in the track label.
func assistTrack(actor trace.GoID) (trace.GoID, error) {
	if actor < 0 || actor == math.MaxInt64 {
		return 0, errors.New("GC mark assist actor cannot be represented on a synthetic track")
	}
	return -actor - 2, nil
}

func (c *runtimeRangeConverter) acceptAssist(e trace.Event, r trace.Range) error {
	if r.Scope.Kind != trace.ResourceGoroutine || e.Time() < 0 {
		return errors.New("invalid GC mark assist scope or timestamp")
	}
	actor := r.Scope.Goroutine()
	track, err := assistTrack(actor)
	if err != nil {
		return err
	}
	if c.opts.gcMark && track == gcMarkTrack {
		return errors.New("GC mark assist actor collides with reserved global mark lane")
	}
	s := &c.assists
	pending, active := s.pending[actor]
	switch e.Kind() {
	case trace.EventRangeActive:
		// A snapshot reports an already-active range, not its start time.
		// Preserve a begin we have observed in this same capture, if any.
		if !active {
			s.activeWithoutBegin++
		}
		return nil
	case trace.EventRangeBegin:
		if active {
			return errors.New("overlapping GC mark assist ranges on one goroutine")
		}
		if _, seen := c.open[track]; !seen {
			if err := c.ensureRuntimeTrack(track, fmt.Sprintf("Go GC mark assist (goroutine %d)", actor)); err != nil {
				return err
			}
		}
		if err := c.prepare(track, 1); err != nil {
			return err
		}
		index := c.events.len()
		if err := c.emit(event{
			Phase: "B", G: track, Time: timestamp(e.Time()), Name: r.Name, Category: "go.gc-assist",
		}); err != nil {
			return err
		}
		if s.pending == nil {
			s.pending = make(map[trace.GoID]assistRange)
		}
		s.pending[actor] = assistRange{start: e.Time(), index: index}
	case trace.EventRangeEnd:
		if !active {
			s.unmatchedEnds++
			return nil
		}
		if e.Time() < pending.start {
			return errors.New("reversed GC mark assist range")
		}
		if err := c.emit(event{Phase: "E", G: track, Time: timestamp(e.Time())}); err != nil {
			return err
		}
		delete(s.pending, actor)
	}
	return nil
}

func (c *runtimeRangeConverter) finishAssists(diag io.Writer) {
	s := &c.assists
	for _, r := range s.pending {
		c.events.discard(r.index, 1)
	}
	if len(s.pending) != 0 || s.unmatchedEnds != 0 || s.activeWithoutBegin != 0 {
		fmt.Fprintf(diag, "go-trace: skipped incomplete GC mark assist ranges (unmatched begins=%d, unmatched ends=%d, active events without begin=%d)\n", len(s.pending), s.unmatchedEnds, s.activeWithoutBegin)
	}
}

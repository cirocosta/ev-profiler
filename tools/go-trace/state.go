package main

import (
	"errors"
	"fmt"
	"slices"
	"unicode/utf8"

	"golang.org/x/exp/trace"
)

// an interval opens one span for the state and one for each stack frame.
// these begins are adjacent, even when other goroutines run before the end.
type interval struct {
	first, depth int
	state        trace.GoState
}

func (c *converter) transition(e trace.Event) error {
	st := e.StateTransition()
	if st.Resource.Kind != trace.ResourceGoroutine {
		return nil
	}
	from, to := st.Goroutine()
	if from == to || from == trace.GoUndetermined {
		return nil // a state snapshot has no entry time
	}
	g := st.Resource.Goroutine()
	if g < 0 || e.Time() < 0 {
		return errors.New("invalid Go transition goroutine or timestamp")
	}
	// a goroutine can have at most one active state interval. only the
	// target's transition out of that state can close its stack.
	if s, ok := c.pending[g]; ok {
		if from != s.state || (from == trace.GoRunnable && to != trace.GoRunning) {
			return fmt.Errorf("unexpected %s -> %s during %s on goroutine %d", from, to, s.state, g)
		}
		delete(c.pending, g)
		if s.depth == 1 {
			if from == trace.GoSyscall {
				c.syscallsWithoutStack++
			} else {
				c.wakesWithoutStack++
			}
		}
		return c.endStack(g, e.Time(), s)
	}

	var begin event
	switch {
	case c.opts.syscalls && to == trace.GoSyscall:
		begin.Name, begin.Category = "Go syscall", "go.syscall"
	case c.opts.syscalls && from == trace.GoSyscall:
		c.unmatchedExits++
		return nil
	case c.opts.wakes && from == trace.GoWaiting && to == trace.GoRunnable:
		begin.Name, begin.Category = "Go wake-to-run", "go.wake"
		// the event's stack and context belong to the waker. the
		// transition resource above identifies the goroutine waiting to run.
		if waker := e.Goroutine(); waker != trace.NoGoroutine {
			begin.Args = wakeArgs{WakerID: waker}
		}
	default:
		return nil
	}
	begin.Phase, begin.G, begin.Time = "B", g, timestamp(e.Time())
	return c.beginStack(begin, e.Stack(), to)
}

func (c *converter) beginStack(begin event, stack trace.Stack, state trace.GoState) error {
	// the trace writer can supply a stack with only an empty frame
	// at PC zero. count it as missing while retaining unresolved PCs.
	// State intervals are decoded sequentially. Reuse the reversed-frame
	// buffer even for deep stacks, clearing reader-owned strings both on
	// success and on every early validation/encoding failure.
	frames := c.frameScratch[:0]
	defer func() {
		clear(frames)
		c.frameScratch = frames[:0]
	}()
	for f := range stack.Frames() {
		if f != (trace.StackFrame{}) {
			// The synthetic state frame also consumes a depth slot.
			if len(frames) == maxDepth-1 {
				return errors.New("span depth exceeds 1024")
			}
			frames = append(frames, f)
		}
	}
	depth := 1 + len(frames)
	if err := c.prepare(begin.G, depth); err != nil {
		return err
	}
	c.pending[begin.G] = interval{c.events.len(), depth, state}
	if err := c.emit(begin); err != nil {
		return err
	}
	// Go reports the leaf first. open callers first at the same instant
	// so the entire stack accounts for a single interval of elapsed time.
	for _, f := range slices.Backward(frames) {
		name := f.Func
		if name == "" {
			name = fmt.Sprintf("PC %#x", f.PC)
		}
		frame := event{
			Phase: "B", G: begin.G, Time: begin.Time, Name: name, Category: begin.Category,
		}
		// Source paths may be private. Preserve them only on explicit request;
		// an absent, invalid or unrepresentable location remains unknown.
		if c.opts.sourceLines && f.Line > 0 && f.Line <= uint64(^uint32(0)) &&
			len(f.File) > 0 && len(f.File) <= 16<<10 && utf8.ValidString(f.File) {
			if err := c.emitSource(frame, f.File, uint32(f.Line)); err != nil {
				return err
			}
		} else if err := c.emit(frame); err != nil {
			return err
		}
	}
	return nil
}

func (c *converter) endStack(g trace.GoID, at trace.Time, s interval) error {
	end := event{Phase: "E", G: g, Time: timestamp(at)}
	for range s.depth {
		if err := c.emit(end); err != nil {
			return err
		}
	}
	return nil
}

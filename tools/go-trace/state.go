package main

import (
	"errors"
	"fmt"
	"slices"

	"golang.org/x/exp/trace"
)

// an interval opens one span for the state and one for each stack frame.
// these begins are adjacent, even when other goroutines run before the end.
type interval struct {
	first, depth int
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
	switch {
	case to == trace.GoSyscall:
		if _, ok := c.syscalls[g]; ok {
			return fmt.Errorf("duplicate syscall entry on goroutine %d", g)
		}
		begin := event{
			Phase: "B", G: g, Time: timestamp(e.Time()), Name: "Go syscall", Category: "go.syscall",
		}
		s, err := c.beginStack(begin, e.Stack())
		if err != nil {
			return err
		}
		c.syscalls[g] = s
	case from == trace.GoSyscall:
		s, ok := c.syscalls[g]
		if !ok {
			c.unmatchedExits++
			return nil
		}
		delete(c.syscalls, g)
		if s.depth == 1 {
			c.missingStacks++
		}
		return c.endStack(g, e.Time(), s)
	}
	return nil
}

func (c *converter) beginStack(begin event, stack trace.Stack) (interval, error) {
	frames := slices.Collect(stack.Frames())
	depth := 1 + len(frames)
	if err := c.prepare(begin.G, depth); err != nil {
		return interval{}, err
	}
	s := interval{len(c.events), depth}
	if err := c.emit(begin); err != nil {
		return interval{}, err
	}
	// Go reports the leaf first. open callers first at the same instant
	// so the entire stack accounts for a single interval of elapsed time.
	for _, f := range slices.Backward(frames) {
		name := f.Func
		if name == "" {
			name = fmt.Sprintf("PC %#x", f.PC)
		}
		if err := c.emit(event{
			Phase: "B", G: begin.G, Time: begin.Time, Name: name, Category: begin.Category,
		}); err != nil {
			return interval{}, err
		}
	}
	return s, nil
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

package main

import (
	"errors"
	"fmt"
	"io"
	"strings"

	"golang.org/x/exp/trace"
)

// One explicit endpoint pair per task. The check diagnoses observed
// endpoints, not causes of missing ones or reconstructed elapsed time.
const maxPairTasks = 100_000
const (
	sawStart uint8 = 1 << iota
	sawEnd
	duplicateEndpoint
	reversedEndpoints
)

type pairSpec struct{ start, end string }

func setEndpoint(dst *string, value string) error {
	if value == "" || *dst != "" {
		return errors.New("pair endpoint must be nonempty and given once")
	}
	*dst = value
	return nil
}

func (o *options) setPairCheck(start, end string) error {
	if start == "" && end == "" {
		return nil
	}
	if start == "" || end == "" || start == end {
		return errors.New("pair check requires distinct start and end selectors")
	}
	for _, endpoint := range []string{start, end} {
		category, message, ok := strings.Cut(endpoint, "=")
		if !ok || o.logPoints[logKey{category, message}] != endpoint {
			return errors.New("pair check endpoints must both be explicitly selected with -log-point")
		}
	}
	o.pairCheck = &pairSpec{start, end}
	return nil
}

type pairState struct {
	first trace.Time
	flags uint8
}

type pairTracker struct {
	spec         pairSpec
	tasks        map[trace.TaskID]pairState
	unattributed int
}

func (p *pairTracker) observe(name string, task trace.TaskID, at trace.Time) error {
	var bit uint8
	switch name {
	case p.spec.start:
		bit = sawStart
	case p.spec.end:
		bit = sawEnd
	default:
		return nil
	}
	if task == trace.BackgroundTask || task == trace.NoTask {
		p.unattributed++
		return nil
	}
	state, seen := p.tasks[task]
	if !seen {
		if len(p.tasks) >= maxPairTasks {
			return errors.New("more than 100000 tasks in log pair check")
		}
		state.first = at
	} else {
		if state.flags&bit != 0 {
			state.flags |= duplicateEndpoint
		}
		if bit == sawStart && state.flags&sawEnd != 0 || bit == sawEnd && state.flags&sawStart != 0 && at < state.first {
			state.flags |= reversedEndpoints
		}
	}
	state.flags |= bit
	p.tasks[task] = state
	return nil
}

type pairCount struct {
	count   int
	example trace.TaskID
}

func (c *pairCount) add(task trace.TaskID) {
	if c.count == 0 || task < c.example {
		c.example = task
	}
	c.count++
}

func (p *pairTracker) report(diag io.Writer) {
	var complete, startOnly, endOnly, duplicate, reversed pairCount
	for task, state := range p.tasks {
		switch {
		case state.flags&duplicateEndpoint != 0:
			duplicate.add(task)
		case state.flags&reversedEndpoints != 0:
			reversed.add(task)
		case state.flags == sawStart:
			startOnly.add(task)
		case state.flags == sawEnd:
			endOnly.add(task)
		case state.flags == sawStart|sawEnd:
			complete.add(task)
		}
	}
	fmt.Fprintf(diag, "go-trace: log pair check (complete=%d, start-only=%d, end-only=%d, duplicate=%d, reversed=%d, unattributed points=%d)\n", complete.count, startOnly.count, endOnly.count, duplicate.count, reversed.count, p.unattributed)
	for _, item := range []struct {
		name  string
		count pairCount
	}{
		{"start-only", startOnly}, {"end-only", endOnly}, {"duplicate", duplicate}, {"reversed", reversed},
	} {
		if item.count.count != 0 {
			fmt.Fprintf(diag, "go-trace: log pair %s example task=%d\n", item.name, item.count.example)
		}
	}
}

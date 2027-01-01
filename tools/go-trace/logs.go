package main

import (
	"errors"
	"strconv"
	"strings"
	"unicode/utf8"

	"golang.org/x/exp/trace"
)

const (
	maxLogSelectors     = 32
	maxLogSelectorBytes = 4096
)

type logKey struct{ category, message string }

// Keep only explicitly requested literal strings. The map values are the
// already validated display names, not strings from the trace reader.
type logPoints map[logKey]string

func (p *logPoints) String() string {
	if p == nil || len(*p) == 0 {
		return ""
	}
	return strconv.Itoa(len(*p)) + " selected log points"
}

func (p *logPoints) Set(value string) error {
	category, message, ok := strings.Cut(value, "=")
	if !ok || category == "" || message == "" || len(value) > maxLogSelectorBytes || !utf8.ValidString(value) {
		return errors.New("log point requires a nonempty CATEGORY=MESSAGE of at most 4096 UTF-8 bytes")
	}
	key := logKey{category, message}
	if _, exists := (*p)[key]; exists {
		return errors.New("duplicate log point selector")
	}
	if len(*p) == maxLogSelectors {
		return errors.New("more than 32 log point selectors")
	}
	if *p == nil {
		*p = make(logPoints)
	}
	(*p)[key] = value
	return nil
}

func (c *converter) logPoint(e trace.Event) error {
	log := e.Log()
	// The reader may reuse a large unrelated string in many Log events.
	// Reject pairs that cannot match a bounded selector before hashing.
	if len(log.Category) == 0 || len(log.Category) >= maxLogSelectorBytes ||
		len(log.Message) == 0 || len(log.Message) > maxLogSelectorBytes-1-len(log.Category) {
		return nil
	}
	name, selected := c.opts.logPoints[logKey{log.Category, log.Message}]
	if !selected {
		return nil
	}
	g := e.Goroutine()
	if g < 0 || e.Time() < 0 {
		return errors.New("invalid Go log goroutine or timestamp")
	}
	// A point occupies one record; reserve space for both edges of
	// every interval start, even if the closing edge is still pending.
	if 2*c.starts+c.marks >= 2*maxSpans {
		return errors.New("more than 4000000 span boundaries and points")
	}
	if c.pairs != nil {
		if err := c.pairs.observe(name, log.Task, e.Time()); err != nil {
			return err
		}
	}
	if err := c.ensureTrack(g); err != nil {
		return err
	}
	if err := c.emitTask(event{
		Phase: "i", Scope: "t", G: g, Time: timestamp(e.Time()),
		Name: name, Category: "go.log",
	}, log.Task); err != nil {
		return err
	}
	c.marks++
	return nil
}

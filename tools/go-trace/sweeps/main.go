// Command sweeps inventories recorded incremental GC sweep ends and observed intervals.
package main

import (
	"bufio"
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
	maxInput   = 256 << 20
	maxEnds    = 100_000
	maxPending = 65_536
	sweepName  = "GC incremental sweep"
)

type sweep struct {
	proc             trace.ProcID
	begin, end       trace.Time
	swept, reclaimed uint64
	complete         bool
}

type catalog struct {
	pending            map[trace.ProcID]trace.Time
	ends               []sweep
	activeWithoutBegin int
	unmatchedEnds      int
}

func (c *catalog) accept(kind trace.EventKind, proc trace.ProcID, at trace.Time, attrs []trace.RangeAttribute, endLimit, pendingLimit int) error {
	if proc < 0 {
		return errors.New("invalid Go sweep processor")
	}
	begin, active := c.pending[proc]
	switch kind {
	case trace.EventRangeActive:
		if !active {
			c.activeWithoutBegin++
		}
	case trace.EventRangeBegin:
		if active {
			return errors.New("overlapping Go sweep ranges on one processor")
		}
		if len(c.pending) >= pendingLimit {
			return errors.New("too many pending Go sweep ranges")
		}
		if c.pending == nil {
			c.pending = make(map[trace.ProcID]trace.Time)
		}
		c.pending[proc] = at
	case trace.EventRangeEnd:
		if active && at < begin {
			return errors.New("reversed Go sweep range")
		}
		if len(c.ends) >= endLimit {
			return errors.New("too many Go sweep ends")
		}
		var swept, reclaimed uint64
		var haveSwept, haveReclaimed bool
		for _, a := range attrs {
			if a.Value.Kind() != trace.ValueUint64 {
				return errors.New("invalid Go sweep attribute type")
			}
			switch a.Name {
			case "bytes swept":
				if haveSwept {
					return errors.New("duplicate bytes swept attribute")
				}
				haveSwept, swept = true, a.Value.Uint64()
			case "bytes reclaimed":
				if haveReclaimed {
					return errors.New("duplicate bytes reclaimed attribute")
				}
				haveReclaimed, reclaimed = true, a.Value.Uint64()
			default:
				return errors.New("unsupported Go sweep attribute")
			}
		}
		if !haveSwept || !haveReclaimed {
			return errors.New("missing Go sweep attributes")
		}
		if !active {
			c.unmatchedEnds++
		}
		c.ends = append(c.ends, sweep{proc: proc, begin: begin, end: at, swept: swept, reclaimed: reclaimed, complete: active})
		delete(c.pending, proc)
	default:
		return errors.New("invalid Go sweep event")
	}
	return nil
}

// All integer fields are decimal strings so even extreme timestamps and
// recorded byte counters survive JSON readers which use double precision.
func appendSweep(dst []byte, s sweep) []byte {
	dst = append(dst, `{"proc":"`...)
	dst = strconv.AppendInt(dst, int64(s.proc), 10)
	dst = append(dst, `","begin_ns":`...)
	if s.complete {
		dst = append(dst, '"')
		dst = strconv.AppendInt(dst, int64(s.begin), 10)
		dst = append(dst, '"')
	} else {
		dst = append(dst, "null"...)
	}
	dst = append(dst, `,"end_ns":"`...)
	dst = strconv.AppendInt(dst, int64(s.end), 10)
	dst = append(dst, `","bytes_swept":"`...)
	dst = strconv.AppendUint(dst, s.swept, 10)
	dst = append(dst, `","bytes_reclaimed":"`...)
	dst = strconv.AppendUint(dst, s.reclaimed, 10)
	return append(dst, `"}`...)
}

func convert(in io.Reader, out io.Writer, inputLimit int64, endLimit, pendingLimit int) error {
	input, reader, err := traceinput.Open(in, inputLimit)
	if err != nil {
		return err
	}
	var result catalog
	for {
		e, err := reader.ReadEvent()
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
		switch e.Kind() {
		case trace.EventRangeActive, trace.EventRangeBegin, trace.EventRangeEnd:
			r := e.Range()
			if r.Name != sweepName {
				continue
			}
			if r.Scope.Kind != trace.ResourceProc {
				return errors.New("invalid Go sweep scope")
			}
			var attrs []trace.RangeAttribute
			if e.Kind() == trace.EventRangeEnd {
				attrs = e.RangeAttributes()
			}
			if err := result.accept(e.Kind(), r.Scope.Proc(), e.Time(), attrs, endLimit, pendingLimit); err != nil {
				return err
			}
		}
	}
	// Publication begins only after validating the complete input. The
	// fixed-width record count caps stored data and encoded output.
	w := bufio.NewWriter(out)
	if _, err := fmt.Fprintf(w, `{"schema":1,"unmatched_begins":%d,"unmatched_ends":%d,"active_without_begin":%d,"ends":[`, len(result.pending), result.unmatchedEnds, result.activeWithoutBegin); err != nil {
		return err
	}
	var row [224]byte
	for i, s := range result.ends {
		buf := row[:0]
		if i != 0 {
			buf = append(buf, ',')
		}
		buf = appendSweep(buf, s)
		if _, err := w.Write(buf); err != nil {
			return err
		}
	}
	if _, err := w.WriteString("]}\n"); err != nil {
		return err
	}
	return w.Flush()
}

func main() {
	flag.Usage = func() { fmt.Fprintln(os.Stderr, "usage: go-trace sweeps < input.trace > sweeps.json") }
	flag.Parse()
	if flag.NArg() != 0 {
		flag.Usage()
		os.Exit(2)
	}
	if err := convert(os.Stdin, os.Stdout, maxInput, maxEnds, maxPending); err != nil {
		fmt.Fprintln(os.Stderr, "go-trace sweeps:", err)
		os.Exit(1)
	}
}

// Command metrics inventories exact process-wide metric observations from a saved Go trace.
package main

import (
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
	maxInput    = 256 << 20
	maxOutput   = 128 << 20
	maxPoints   = 1_000_000
	maxChunk    = 256 << 10
	maxBlock    = 4096
	header      = `{"schema":1,"points":[`
	footer      = "]}\n"
	pointPrefix = `{"trace_time_ns":"`
	pointName   = `","name":"`
	pointValue  = `","value":"`
	pointEnd    = `"}`
	pointFixed  = len(pointPrefix) + len(pointName) + len(pointValue) + len(pointEnd)
)

// The pinned trace reader's process-wide unsigned metric names. This is
// intentionally not an arbitrary label exporter or a sampled stack profile.
func knownMetric(name string) bool { return metricKind(name) != unknownMetric }

// Decimal strings preserve the reader's exact int64/uint64 values, including
// values outside JSON consumers' exact f64 range. The checked names contain
// no characters needing JSON escaping.
func appendPoint(dst []byte, at trace.Time, name string, value uint64) []byte {
	dst = append(dst, pointPrefix...)
	dst = strconv.AppendInt(dst, int64(at), 10)
	dst = append(dst, pointName...)
	dst = append(dst, name...)
	dst = append(dst, pointValue...)
	dst = strconv.AppendUint(dst, value, 10)
	return append(dst, pointEnd...)
}

type retainedPoint struct {
	at    trace.Time
	value uint64
	kind  metricID
}

type metricID uint8

const (
	unknownMetric metricID = iota
	procsMetric
	objectsMetric
	goalMetric
)
const (
	procsName   = "/sched/gomaxprocs:threads"
	objectsName = "/memory/classes/heap/objects:bytes"
	goalName    = "/gc/heap/goal:bytes"
)

var metricNames = [...]string{procsMetric: procsName, objectsMetric: objectsName, goalMetric: goalName}

func metricKind(name string) metricID {
	switch name {
	case procsName:
		return procsMetric
	case objectsName:
		return objectsMetric
	case goalName:
		return goalMetric
	}
	return unknownMetric
}

// Count decimal digits without encoding or allocating. Recursion is bounded
// by the fixed uint64 domain.
func unsignedLen(n uint64) int {
	if n >= 100_000_000_000_000_000 {
		if n >= 10_000_000_000_000_000_000 {
			return 20
		}
		if n >= 1_000_000_000_000_000_000 {
			return 19
		}
		return 18
	}
	if n >= 100_000_000 {
		return 8 + unsignedLen(n/100_000_000)
	}
	if n >= 10000 {
		if n >= 10000000 {
			return 8
		}
		if n >= 1000000 {
			return 7
		}
		if n >= 100000 {
			return 6
		}
		return 5
	}
	if n >= 1000 {
		return 4
	}
	if n >= 100 {
		return 3
	}
	if n >= 10 {
		return 2
	}
	return 1
}

func signedLen(n int64) int {
	if n < 0 {
		return 1 + unsignedLen(-uint64(n))
	}
	return unsignedLen(uint64(n))
}

func pointSize(at trace.Time, name string, value uint64) int {
	return pointFixed + signedLen(int64(at)) + len(name) + unsignedLen(value)
}

func convert(in io.Reader, out io.Writer, selected string, inputLimit int64, outputLimit, pointLimit int) error {
	if selected != "" && !knownMetric(selected) {
		return errors.New("unknown Go trace metric")
	}
	if pointLimit < 0 {
		return errors.New("negative Go trace metric point limit")
	}
	if outputLimit < len(header)+len(footer) {
		return errors.New("Go metric catalog exceeds output byte limit")
	}
	input, reader, err := traceinput.Open(in, inputLimit)
	if err != nil {
		return err
	}
	// Retain compact typed records until physical EOF validation. Calculate
	// encoded length before retaining each point so no invalid catalog is
	// written, but serialize only after validation.
	var blocks [][]retainedPoint
	var block []retainedPoint
	remaining := outputLimit - len(header) - len(footer)
	points := 0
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
		if event.Kind() != trace.EventMetric {
			continue
		}
		m := event.Metric()
		if selected != "" && selected != m.Name {
			continue
		}
		kind := metricKind(m.Name)
		if kind == unknownMetric || m.Value.Kind() != trace.ValueUint64 {
			return errors.New("unsupported recorded Go trace metric")
		}
		if points == pointLimit {
			return errors.New("too many recorded Go trace metric points")
		}
		at, value := event.Time(), m.Value.Uint64()
		n := pointSize(at, metricNames[kind], value)
		if points != 0 {
			n++
		}
		if n > remaining {
			return errors.New("Go metric catalog exceeds output byte limit")
		}
		if len(block) == cap(block) {
			if len(block) != 0 {
				blocks = append(blocks, block)
			}
			block = make([]retainedPoint, 0, min(pointLimit-points, maxBlock, max(8, cap(block)*2)))
		}
		block = append(block, retainedPoint{at, value, kind})
		remaining -= n
		points++
	}
	if len(block) != 0 {
		blocks = append(blocks, block)
	}
	// Physical EOF and all length/count validation completed before any writes.
	return writeCatalog(out, blocks, outputLimit-remaining)
}

func writeCatalog(out io.Writer, blocks [][]retainedPoint, encodedSize int) error {
	remaining := encodedSize
	body := append(make([]byte, 0, min(remaining, 4096)), header...)
	var row [160]byte
	first := true
	for _, block := range blocks {
		for _, p := range block {
			scratch := row[:0]
			if !first {
				scratch = append(scratch, ',')
			}
			first = false
			scratch = appendPoint(scratch, p.at, metricNames[p.kind], p.value)
			if cap(body)-len(body) < len(scratch) {
				if err := writeChunk(out, body); err != nil {
					return err
				}
				remaining -= len(body)
				// Reuse the buffer when it can hold the next bounded chunk.
				// io.Writer must not retain it after Write returns.
				nextCap := min(remaining, cap(body)*2, maxChunk)
				if nextCap > cap(body) {
					body = make([]byte, 0, nextCap)
				} else {
					body = body[:0]
				}
			}
			body = append(body, scratch...)
		}
	}
	if cap(body)-len(body) < len(footer) {
		if err := writeChunk(out, body); err != nil {
			return err
		}
		body = body[:0]
	}
	body = append(body, footer...)
	return writeChunk(out, body)
}

func writeChunk(out io.Writer, chunk []byte) error {
	n, err := out.Write(chunk)
	if err == nil && n != len(chunk) {
		return io.ErrShortWrite
	}
	return err
}

func main() {
	var selected string
	flag.StringVar(&selected, "metric", "", "retain only this exact metric name (default: all supported names)")
	flag.Usage = func() {
		fmt.Fprintln(os.Stderr, "usage: go-trace metrics [-metric NAME] < input.trace > metrics.json")
		flag.PrintDefaults()
	}
	flag.Parse()
	if flag.NArg() != 0 || (selected != "" && !knownMetric(selected)) {
		flag.Usage()
		os.Exit(2)
	}
	if err := convert(os.Stdin, os.Stdout, selected, maxInput, maxOutput, maxPoints); err != nil {
		fmt.Fprintln(os.Stderr, "go-trace metrics:", err)
		os.Exit(1)
	}
}

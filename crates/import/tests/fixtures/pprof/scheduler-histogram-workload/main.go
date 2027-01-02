// Owned lab workload comparing a process-wide sampled scheduler histogram
// with a native trace-derived scheduler profile.
package main

import (
	"fmt"
	"os"
	"runtime"
	"runtime/metrics"
	"runtime/trace"
)

func histogramCount() uint64 {
	samples := []metrics.Sample{{Name: "/sched/latencies:seconds"}}
	metrics.Read(samples)
	var total uint64
	for _, n := range samples[0].Value.Float64Histogram().Counts {
		total += n
	}
	return total
}

//go:noinline
func yieldLoop() {
	for range 80_000 {
		runtime.Gosched()
	}
}

func main() {
	if len(os.Args) != 2 {
		fmt.Fprintln(os.Stderr, "usage: scheduler-histogram-workload OUTPUT.trace")
		os.Exit(2)
	}
	runtime.GOMAXPROCS(1)
	f, err := os.Create(os.Args[1])
	if err != nil {
		panic(err)
	}
	if err := trace.Start(f); err != nil {
		panic(err)
	}
	before := histogramCount()
	yieldLoop()
	after := histogramCount()
	trace.Stop()
	if err := f.Close(); err != nil {
		panic(err)
	}
	if after < before {
		panic("scheduler histogram count went backwards")
	}
	fmt.Printf("before=%d after=%d delta=%d\n", before, after, after-before)
}

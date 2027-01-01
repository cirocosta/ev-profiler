// A small owned CPU workload for replay benchmarking, not a sampling benchmark.
package main

import (
	"flag"
	"os"
	"runtime"
	"runtime/pprof"
	"runtime/trace"
	"sync"
	"time"
)

var sink [4]uint64

//go:noinline
func work(x uint64, until time.Time) uint64 {
	for time.Now().Before(until) {
		for i := 0; i < 10000; i++ {
			x ^= x << 13
			x ^= x >> 7
			x ^= x << 17
		}
	}
	return x
}

//go:noinline
func depth(x uint64, n int, until time.Time) uint64 {
	if n == 0 {
		return work(x, until)
	}
	return depth(x, n-1, until) + x
}

func check(err error) {
	if err != nil {
		panic(err)
	}
}

func main() {
	distinct := flag.Bool("distinct", false, "vary stack depth frequently")
	flag.Parse()
	runtime.GOMAXPROCS(4)
	name, duration := "repeat", 8*time.Second
	if *distinct {
		name, duration = "distinct", 5*time.Second
	}
	f, err := os.Create(name + ".trace")
	check(err)
	p, err := os.Create(name + ".pprof")
	check(err)
	check(trace.Start(f))
	check(pprof.StartCPUProfile(p))
	until := time.Now().Add(duration)
	var wg sync.WaitGroup
	for i := range 4 {
		wg.Add(1)
		go func() {
			defer wg.Done()
			x := uint64(i + 1)
			if *distinct {
				for time.Now().Before(until) {
					x ^= x << 13
					x ^= x >> 7
					x ^= x << 17
					x = depth(x, int(x%48), time.Now().Add(400*time.Microsecond))
				}
			} else {
				x = depth(x, 16+i, until)
			}
			sink[i] = x
		}()
	}
	wg.Wait()
	pprof.StopCPUProfile()
	trace.Stop()
	check(p.Close())
	check(f.Close())
	runtime.KeepAlive(sink)
}

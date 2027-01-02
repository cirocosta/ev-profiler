package main

import (
	"fmt"
	"os"
	"runtime"
	"runtime/metrics"
	"runtime/pprof"
	"strconv"
	"sync"
	"time"
)

func waitSeconds() float64 {
	s := []metrics.Sample{{Name: "/sync/mutex/wait/total:seconds"}}
	metrics.Read(s)
	return s[0].Value.Float64()
}

//go:noinline
func contend(mu *sync.Mutex) {
	for range 100 {
		mu.Lock()
		time.Sleep(100 * time.Microsecond)
		mu.Unlock()
	}
}

func main() {
	if len(os.Args) != 3 {
		panic("usage: workload PROFILE MUTEX_PROFILE_FRACTION")
	}
	fraction, err := strconv.Atoi(os.Args[2])
	if err != nil || fraction < 0 {
		panic("invalid profile fraction")
	}
	runtime.GOMAXPROCS(2)
	runtime.SetMutexProfileFraction(fraction)
	before := waitSeconds()
	start := time.Now()
	var mu sync.Mutex
	var wg sync.WaitGroup
	for range 8 {
		wg.Go(func() { contend(&mu) })
	}
	wg.Wait()
	elapsed := time.Since(start).Seconds()
	after := waitSeconds()
	f, err := os.Create(os.Args[1])
	if err != nil {
		panic(err)
	}
	if err := pprof.Lookup("mutex").WriteTo(f, 0); err != nil {
		panic(err)
	}
	if err := f.Close(); err != nil {
		panic(err)
	}
	fmt.Printf("fraction=%d before=%.9f after=%.9f delta=%.9f elapsed=%.9f\n", fraction, before, after, after-before, elapsed)
}

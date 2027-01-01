package main

import (
	"context"
	"os"
	"runtime"
	"runtime/pprof"
	"runtime/trace"
	"sync"
	"time"
)

var sink [2]uint64

//go:noinline
func chew(seed uint64, until time.Time) uint64 {
	for time.Now().Before(until) {
		for i := 0; i < 10000; i++ {
			seed ^= seed << 13
			seed ^= seed >> 7
			seed ^= seed << 17
		}
	}
	return seed
}
func main() {
	runtime.GOMAXPROCS(2)
	tf, e := os.Create("cpu.trace")
	if e != nil {
		panic(e)
	}
	cf, e := os.Create("cpu.pprof")
	if e != nil {
		panic(e)
	}
	if e = trace.Start(tf); e != nil {
		panic(e)
	}
	if e = pprof.StartCPUProfile(cf); e != nil {
		panic(e)
	}
	var wg sync.WaitGroup
	for i, name := range []string{"parse", "render"} {
		wg.Add(1)
		go func() {
			defer wg.Done()
			pprof.Do(context.Background(), pprof.Labels("phase", name), func(ctx context.Context) {
				trace.WithRegion(ctx, name, func() { sink[i] = chew(uint64(i+1), time.Now().Add(550*time.Millisecond)) })
			})
		}()
	}
	wg.Wait()
	pprof.StopCPUProfile()
	trace.Stop()
	if e = cf.Close(); e != nil {
		panic(e)
	}
	if e = tf.Close(); e != nil {
		panic(e)
	}
	runtime.KeepAlive(sink)
}

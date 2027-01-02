// Command correlate creates an owned trace with simultaneous CPU work,
// plus work on the target goroutine before and after the selected region.
package main

import (
	"context"
	"os"
	"runtime"
	"runtime/pprof"
	"runtime/trace"
	"time"
)

var sinks [2]uint64

//go:noinline
func chew(seed uint64, duration time.Duration) uint64 {
	until := time.Now().Add(duration)
	for time.Now().Before(until) {
		for i := 0; i < 10000; i++ {
			seed ^= seed << 13
			seed ^= seed >> 7
			seed ^= seed << 17
		}
	}
	return seed
}

func check(err error) {
	if err != nil {
		panic(err)
	}
}

func main() {
	runtime.GOMAXPROCS(2)
	tf, err := os.Create("cpu.trace")
	check(err)
	cf, err := os.Create("cpu.pprof")
	check(err)
	check(trace.Start(tf))
	check(pprof.StartCPUProfile(cf))
	ctx, task := trace.NewTask(context.Background(), "request")
	ready, done := make(chan struct{}), make(chan struct{})
	go func() {
		defer close(done)
		<-ready
		trace.WithRegion(context.Background(), "other", func() {
			sinks[1] = chew(2, 700*time.Millisecond)
		})
	}()
	pprof.Do(ctx, pprof.Labels("role", "request-worker"), func(ctx context.Context) {
		trace.WithRegion(ctx, "prepare", func() { sinks[0] = chew(1, 200*time.Millisecond) })
		trace.WithRegion(ctx, "selected", func() {
			close(ready)
			sinks[0] = chew(sinks[0], 400*time.Millisecond)
		})
		trace.WithRegion(ctx, "finish", func() { sinks[0] = chew(sinks[0], 200*time.Millisecond) })
	})
	task.End()
	<-done
	pprof.StopCPUProfile()
	trace.Stop()
	check(cf.Close())
	check(tf.Close())
	runtime.KeepAlive(sinks)
}

// Command incident captures an owned two-request worker queue with an
// artificial resource wait and an unrelated CPU worker. It serves no traffic.
package main

import (
	"context"
	"os"
	"runtime"
	"runtime/pprof"
	"runtime/trace"
	"time"
)

type request struct {
	ctx  context.Context
	task *trace.Task
	mode string
}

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

func worker(queue <-chan request, release <-chan struct{}, waiting chan<- struct{}, done chan<- struct{}) {
	defer close(done)
	for req := range queue {
		trace.Log(req.ctx, "phase", "started")
		pprof.Do(req.ctx, pprof.Labels("request", req.mode), func(ctx context.Context) {
			trace.WithRegion(ctx, "request."+req.mode, func() {
				if req.mode == "slow" {
					close(waiting)
					<-release
				}
				runtime.Gosched()
				sinks[0] = chew(1, 120*time.Millisecond)
			})
		})
		trace.Log(req.ctx, "phase", "completed")
		req.task.End()
	}
}

func enqueue(queue chan<- request, mode string) {
	ctx, task := trace.NewTask(context.Background(), "request."+mode)
	trace.Log(ctx, "phase", "accepted")
	queue <- request{ctx, task, mode}
}

func main() {
	runtime.GOMAXPROCS(2)
	tf, err := os.Create("incident.trace")
	check(err)
	cf, err := os.Create("incident.pprof")
	check(err)
	check(trace.Start(tf))
	check(pprof.StartCPUProfile(cf))

	queue := make(chan request, 2)
	release, waiting, done := make(chan struct{}), make(chan struct{}), make(chan struct{})
	go worker(queue, release, waiting, done)
	enqueue(queue, "slow")
	<-waiting
	enqueue(queue, "queued")
	close(queue)
	backgroundDone := make(chan struct{})
	go func() {
		defer close(backgroundDone)
		pprof.Do(context.Background(), pprof.Labels("role", "background"), func(ctx context.Context) {
			trace.WithRegion(ctx, "background", func() { sinks[1] = chew(2, 400*time.Millisecond) })
		})
	}()
	// This is an injected service delay, not a latency prediction.
	time.Sleep(100 * time.Millisecond)
	close(release)
	<-done
	<-backgroundDone
	pprof.StopCPUProfile()
	trace.Stop()
	check(cf.Close())
	check(tf.Close())
	runtime.KeepAlive(sinks)
}

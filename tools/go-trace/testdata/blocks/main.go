// Owned waiting intervals, wake-to-run transitions and capture boundaries.
package main

import (
	"context"
	"os"
	"runtime"
	"runtime/trace"
	"strconv"
	"sync"
	"time"
)

func check(err error) {
	if err != nil {
		panic(err)
	}
}

//go:noinline
func preexisting(ready, release, done chan struct{}) {
	close(ready)
	<-release
	close(done)
}

//go:noinline
func channelWait(ready, release, done chan struct{}, rounds int) {
	ctx := context.Background()
	for range rounds {
		trace.WithRegion(ctx, "owned.channel", func() {
			ready <- struct{}{}
			<-release
		})
	}
	close(done)
}

//go:noinline
func mutexWait(mu *sync.Mutex, ready, done chan struct{}) {
	trace.WithRegion(context.Background(), "owned.mutex", func() {
		close(ready)
		mu.Lock()
		mu.Unlock()
	})
	close(done)
}

//go:noinline
func sleepWait(done chan struct{}) {
	trace.WithRegion(context.Background(), "owned.sleep", func() {
		time.Sleep(time.Millisecond)
	})
	close(done)
}

//go:noinline
func lingering(ready, release, done chan struct{}) {
	close(ready)
	<-release
	close(done)
}

func main() {
	if len(os.Args) != 3 {
		panic("usage: workload TRACE ROUNDS")
	}
	rounds, err := strconv.Atoi(os.Args[2])
	check(err)
	if rounds < 1 {
		panic("rounds must be positive")
	}
	runtime.GOMAXPROCS(1)
	ready, release, done := make(chan struct{}), make(chan struct{}), make(chan struct{})
	go preexisting(ready, release, done)
	<-ready
	runtime.Gosched()
	f, err := os.Create(os.Args[1])
	check(err)
	check(trace.Start(f))
	close(release)
	<-done
	runtime.Gosched()

	channelReady, channelRelease, channelDone := make(chan struct{}, 1), make(chan struct{}), make(chan struct{})
	go channelWait(channelReady, channelRelease, channelDone, rounds)
	for range rounds {
		<-channelReady
		runtime.Gosched()
		channelRelease <- struct{}{}
	}
	<-channelDone
	runtime.Gosched()

	var mu sync.Mutex
	mu.Lock()
	mutexReady, mutexDone := make(chan struct{}), make(chan struct{})
	go mutexWait(&mu, mutexReady, mutexDone)
	<-mutexReady
	runtime.Gosched()
	mu.Unlock()
	<-mutexDone

	sleepDone := make(chan struct{})
	go sleepWait(sleepDone)
	<-sleepDone

	lateReady, lateRelease, lateDone := make(chan struct{}), make(chan struct{}), make(chan struct{})
	go lingering(lateReady, lateRelease, lateDone)
	<-lateReady
	runtime.Gosched()
	trace.Stop()
	check(f.Close())
	close(lateRelease)
	<-lateDone
}

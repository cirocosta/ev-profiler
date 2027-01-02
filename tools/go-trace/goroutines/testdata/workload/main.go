// Owned goroutines with lifetimes crossing a trace capture boundary.
package main

import (
	"context"
	"os"
	"runtime"
	"runtime/trace"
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
	trace.Log(context.Background(), "fixture", "preexisting-release")
	close(done)
}

//go:noinline
func shortWorker(done chan struct{}) {
	close(done)
}

//go:noinline
func lingering(ready, release, done chan struct{}) {
	close(ready)
	<-release
	close(done)
}

func main() {
	if len(os.Args) != 2 {
		panic("usage: workload TRACE")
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

	shortDone := make(chan struct{})
	go shortWorker(shortDone)
	<-shortDone
	runtime.Gosched()

	lateReady, lateRelease, lateDone := make(chan struct{}), make(chan struct{}), make(chan struct{})
	go lingering(lateReady, lateRelease, lateDone)
	<-lateReady
	runtime.Gosched()
	trace.Stop()
	check(f.Close())
	close(lateRelease)
	<-lateDone
}

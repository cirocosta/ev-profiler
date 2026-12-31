package main

import (
	"os"
	"runtime"
	"runtime/pprof"
	"sync"
	"time"
)

func snapshot(kind, filename string) {
	f, err := os.Create(filename)
	if err != nil {
		panic(err)
	}
	if err := pprof.Lookup(kind).WriteTo(f, 0); err != nil {
		panic(err)
	}
	if err := f.Close(); err != nil {
		panic(err)
	}
}

//go:noinline
func heldWorker(ch <-chan struct{}, ready *sync.WaitGroup) {
	ready.Done()
	<-ch
}

//go:noinline
func abandonedWorker(ready *sync.WaitGroup) {
	private := make(chan struct{})
	ready.Done()
	<-private
}

func main() {
	var ready sync.WaitGroup
	keep := make(chan struct{})
	ready.Add(1)
	go heldWorker(keep, &ready)
	ready.Wait()
	runtime.Gosched()
	snapshot("goroutineleak", "no-leaks.pprof")
	ready.Add(2)
	go abandonedWorker(&ready)
	go abandonedWorker(&ready)
	ready.Wait()
	time.Sleep(10 * time.Millisecond)
	snapshot("goroutine", "goroutines.pprof")
	snapshot("goroutineleak", "leaks.pprof")
	close(keep)
}

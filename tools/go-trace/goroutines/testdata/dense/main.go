// Owned large lifecycle capture used for replay benchmarks, not capture timing.
package main

import (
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
func worker(done chan struct{}) {
	close(done)
}

func main() {
	if len(os.Args) != 2 {
		panic("usage: workload TRACE")
	}
	runtime.GOMAXPROCS(1)
	f, err := os.Create(os.Args[1])
	check(err)
	check(trace.Start(f))
	for range 50_000 {
		done := make(chan struct{})
		go worker(done)
		<-done
	}
	runtime.Gosched()
	trace.Stop()
	check(f.Close())
}

// Generates a bounded, owned allocation-heavy trace for catalog benchmarks.
package main

import (
	"os"
	"runtime"
	"runtime/debug"
	"runtime/trace"
	"sync"
)

type node struct {
	p    *node
	data [240]byte
}

var retained [2][1024]*node

func main() {
	runtime.GOMAXPROCS(2)
	debug.SetGCPercent(25)
	if err := trace.Start(os.Stdout); err != nil {
		panic(err)
	}
	var wg sync.WaitGroup
	for g := range 2 {
		wg.Go(func() {
			for n := range 8_000_000 {
				retained[g][n%1024] = &node{data: [240]byte{byte(n)}}
			}
		})
	}
	wg.Wait()
	trace.Stop()
	runtime.KeepAlive(retained)
}

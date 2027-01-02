// Owned laboratory workload: dynamic byte-slice lengths at a single call site.
package main

import (
	"fmt"
	"os"
	"runtime"
	"runtime/pprof"
)

//go:noinline
func allocate(n int) []byte { return make([]byte, n) }

func main() {
	if len(os.Args) != 2 {
		fmt.Fprintln(os.Stderr, "usage: heap-size-workload OUTPUT.pprof")
		os.Exit(2)
	}
	runtime.MemProfileRate = 1
	lengths := [...]int{33, 35, 63, 65, 1023, 1025, 33, 65}
	var retained [len(lengths)][]byte
	for i, n := range lengths {
		retained[i] = allocate(n)
		retained[i][0] = byte(i)
	}
	// Publish allocation accounting; keep each backing array live.
	runtime.GC()
	runtime.GC()
	f, err := os.Create(os.Args[1])
	if err != nil {
		panic(err)
	}
	if err := pprof.WriteHeapProfile(f); err != nil {
		panic(err)
	}
	if err := f.Close(); err != nil {
		panic(err)
	}
	runtime.KeepAlive(retained)
}

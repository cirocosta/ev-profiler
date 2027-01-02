package main

import (
	"fmt"
	"os"
	"runtime"
	"runtime/pprof"
)

var early, later []byte

//go:noinline
func earlyBuffer() []byte { return make([]byte, 512<<10) }

//go:noinline
func laterBuffer() []byte { return make([]byte, 1024<<10) }
func snap(name string) {
	var mem runtime.MemStats
	runtime.ReadMemStats(&mem)
	fmt.Printf("%s gc=%d forced=%d heap_alloc=%d\n", name, mem.NumGC, mem.NumForcedGC, mem.HeapAlloc)
	f, err := os.Create(name + ".pprof")
	if err != nil {
		panic(err)
	}
	if err = pprof.Lookup("heap").WriteTo(f, 0); err != nil {
		panic(err)
	}
	if err = f.Close(); err != nil {
		panic(err)
	}
}
func main() {
	runtime.MemProfileRate = 1
	early = earlyBuffer()
	snap("first")
	later = laterBuffer()
	snap("second")
	runtime.GC()
	snap("postgc1")
	runtime.GC()
	snap("postgc2")
	early = nil
	later = nil
	snap("released_before_gc")
	runtime.GC()
	snap("released_gc1")
	runtime.GC()
	snap("released_gc2")
}

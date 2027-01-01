package main

import (
	"os"
	"runtime"
	"runtime/pprof"
)

var first, second []byte

//go:noinline
func holdFirst() []byte {
	b := make([]byte, 512<<10)
	b[0] = 1
	return b
}

//go:noinline
func holdSecond() []byte {
	b := make([]byte, 256<<10)
	b[0] = 2
	return b
}
func snapshot(path string) {
	runtime.GC()
	runtime.GC()
	f, err := os.Create(path)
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
	first = holdFirst()
	snapshot("before.pprof")
	first = nil
	second = holdSecond()
	snapshot("after.pprof")
	runtime.KeepAlive(second)
}

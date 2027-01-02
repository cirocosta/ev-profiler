package main

import (
	"context"
	"os"
	"runtime"
	"runtime/debug"
	"runtime/trace"
)

func main() {
	runtime.GOMAXPROCS(2)
	debug.SetGCPercent(-1)
	debug.SetMemoryLimit(1 << 62)
	if err := trace.Start(os.Stdout); err != nil {
		panic(err)
	}
	trace.WithRegion(context.Background(), "forced collection", func() { runtime.GC() })
	trace.Stop()
}

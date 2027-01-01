package main

import (
	"context"
	"os"
	"runtime"
	"runtime/pprof"
	"runtime/trace"
	"time"
)

var sink uint64

//go:noinline
func chew(until time.Time) {
	x := sink + 1
	for time.Now().Before(until) {
		for i := 0; i < 10000; i++ {
			x ^= x << 13
			x ^= x >> 7
			x ^= x << 17
		}
	}
	sink = x
}

func check(err error) {
	if err != nil {
		panic(err)
	}
}

func snapshot(fr *trace.FlightRecorder, path string) {
	f, err := os.Create(path)
	check(err)
	_, err = fr.WriteTo(f)
	check(err)
	check(f.Close())
}

func phase(name string) {
	pprof.Do(context.Background(), pprof.Labels("phase", name), func(ctx context.Context) {
		trace.WithRegion(ctx, name, func() { chew(time.Now().Add(350 * time.Millisecond)) })
	})
}

func main() {
	runtime.GOMAXPROCS(2)
	fr := trace.NewFlightRecorder(trace.FlightRecorderConfig{MinAge: time.Minute, MaxBytes: 4 << 20})
	check(fr.Start())
	f, err := os.Create("cpu.pprof")
	check(err)
	check(pprof.StartCPUProfile(f))
	phase("first")
	snapshot(fr, "first.trace")
	phase("second")
	snapshot(fr, "second.trace")
	pprof.StopCPUProfile()
	check(f.Close())
	fr.Stop()
	runtime.KeepAlive(sink)
}

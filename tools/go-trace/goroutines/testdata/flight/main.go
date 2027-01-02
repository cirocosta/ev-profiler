// Owned overlapping FlightRecorder snapshots across a worker lifetime.
package main

import (
	"os"
	"path/filepath"
	"runtime"
	"runtime/trace"
	"time"
)

func check(err error) {
	if err != nil {
		panic(err)
	}
}

//go:noinline
func worker(ready, release, done chan struct{}) {
	close(ready)
	<-release
	close(done)
}

func snapshot(fr *trace.FlightRecorder, path string) {
	f, err := os.Create(path)
	check(err)
	_, err = fr.WriteTo(f)
	check(err)
	check(f.Close())
}

func main() {
	if len(os.Args) != 2 {
		panic("usage: workload DIRECTORY")
	}
	runtime.GOMAXPROCS(1)
	fr := trace.NewFlightRecorder(trace.FlightRecorderConfig{MinAge: time.Minute, MaxBytes: 4 << 20})
	check(fr.Start())
	ready, release, done := make(chan struct{}), make(chan struct{}), make(chan struct{})
	go worker(ready, release, done)
	<-ready
	runtime.Gosched()
	snapshot(fr, filepath.Join(os.Args[1], "first.trace"))
	close(release)
	<-done
	runtime.Gosched()
	snapshot(fr, filepath.Join(os.Args[1], "second.trace"))
	fr.Stop()
}

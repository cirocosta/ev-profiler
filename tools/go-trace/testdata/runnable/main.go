// Owned trace of creation, explicit scheduling yields and syscall return.
package main

import (
	"context"
	"os"
	"runtime"
	"runtime/trace"
	"strconv"
	"syscall"
	"time"
)

func check(err error) {
	if err != nil {
		panic(err)
	}
}

//go:noinline
func yieldWorker(done chan struct{}, rounds int) {
	trace.WithRegion(context.Background(), "owned.yield", func() {
		for range rounds {
			runtime.Gosched()
		}
	})
	close(done)
}

//go:noinline
func spawnOnly(done chan struct{}, rounds int) {
	go yieldWorker(done, rounds)
}

//go:noinline
func pipeReader(fd int, ready, done chan struct{}) {
	trace.WithRegion(context.Background(), "owned.read", func() {
		close(ready)
		var data [1]byte
		n, err := syscall.Read(fd, data[:])
		check(err)
		if n != 1 {
			panic("short pipe read")
		}
	})
	close(done)
}

//go:noinline
func keepP() {
	deadline := time.Now().Add(2 * time.Millisecond)
	for time.Now().Before(deadline) {
	}
}

func main() {
	if len(os.Args) != 3 {
		panic("usage: workload TRACE ROUNDS")
	}
	rounds, err := strconv.Atoi(os.Args[2])
	check(err)
	if rounds < 1 {
		panic("rounds must be positive")
	}
	runtime.GOMAXPROCS(1)
	var fds [2]int
	check(syscall.Pipe(fds[:]))
	defer syscall.Close(fds[0])
	defer syscall.Close(fds[1])
	f, err := os.Create(os.Args[1])
	check(err)
	check(trace.Start(f))

	done := make(chan struct{})
	spawnOnly(done, rounds)
	runtime.Gosched()
	<-done
	runtime.Gosched()

	ready, readDone := make(chan struct{}), make(chan struct{})
	go pipeReader(fds[0], ready, readDone)
	<-ready
	// Allow the reader to block in a raw syscall, not netpoll.
	runtime.Gosched()
	_, err = syscall.Write(fds[1], []byte{1})
	check(err)
	// Keep the sole P busy so syscall return has an opportunity to enter
	// Runnable. The verifier checks the actual recorded transition.
	keepP()
	<-readDone
	trace.Stop()
	check(f.Close())
}

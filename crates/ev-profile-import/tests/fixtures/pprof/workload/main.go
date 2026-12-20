// A small workload for profile fixtures: a recursive sort, a hash loop,
// allocations that are kept, and goroutines that contend on a mutex.
package main

import (
	"crypto/sha256"
	"os"
	"runtime"
	"runtime/pprof"
	"sort"
	"sync"
	"time"
)

var kept [][]byte

//go:noinline
func fib(n int) int {
	if n < 2 {
		return n
	}
	return fib(n-1) + fib(n-2)
}

//go:noinline
func hash(rounds int) [32]byte {
	sum := sha256.Sum256([]byte("workload"))
	for i := 0; i < rounds; i++ {
		sum = sha256.Sum256(sum[:])
	}
	return sum
}

//go:noinline
func order(n int) int {
	values := make([]int, n)
	for i := range values {
		values[i] = (i * 7919) % n
	}
	sort.Ints(values)
	return values[n/2]
}

//go:noinline
func allocate(n int) {
	for i := 0; i < n; i++ {
		kept = append(kept, make([]byte, 4096))
	}
}

//go:noinline
func contend(workers int) {
	var mu sync.Mutex
	var wg sync.WaitGroup
	for w := 0; w < workers; w++ {
		wg.Add(1)
		go func() {
			defer wg.Done()
			for i := 0; i < 200; i++ {
				mu.Lock()
				time.Sleep(20 * time.Microsecond)
				mu.Unlock()
			}
		}()
	}
	wg.Wait()
}

func write(name, path string) {
	f, err := os.Create(path)
	if err != nil {
		panic(err)
	}
	defer f.Close()
	if err := pprof.Lookup(name).WriteTo(f, 0); err != nil {
		panic(err)
	}
}

func main() {
	runtime.MemProfileRate = 4096
	runtime.SetMutexProfileFraction(1)
	runtime.SetBlockProfileRate(1)
	cpu, err := os.Create("cpu.pprof")
	if err != nil {
		panic(err)
	}
	if err := pprof.StartCPUProfile(cpu); err != nil {
		panic(err)
	}
	total := 0
	for round := 0; round < 60; round++ {
		total += fib(32)
		total += int(hash(400000)[0])
		total += order(400000)
	}
	allocate(2000)
	contend(4)
	pprof.StopCPUProfile()
	cpu.Close()
	runtime.GC()
	write("allocs", "allocs.pprof")
	write("mutex", "mutex.pprof")
	write("block", "block.pprof")
	if total == 0 {
		os.Exit(1)
	}
}

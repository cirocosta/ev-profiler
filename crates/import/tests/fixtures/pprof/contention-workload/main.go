package main

import (
	"os"
	"runtime"
	"runtime/pprof"
	"sync"
	"time"
)

func main() {
	name, mode := os.Args[1], os.Args[2]
	if mode != "disabled" {
		runtime.SetBlockProfileRate(1)
		runtime.SetMutexProfileFraction(1)
	}
	if mode != "idle" {
		var m sync.Mutex
		var wg sync.WaitGroup
		for range 4 {
			wg.Add(1)
			go func() {
				defer wg.Done()
				for range 20 {
					m.Lock()
					time.Sleep(100 * time.Microsecond)
					m.Unlock()
				}
			}()
		}
		wg.Wait()
	}
	f, e := os.Create(name + ".pprof")
	if e != nil {
		panic(e)
	}
	if e = pprof.Lookup(name).WriteTo(f, 0); e != nil {
		panic(e)
	}
	if e = f.Close(); e != nil {
		panic(e)
	}
}

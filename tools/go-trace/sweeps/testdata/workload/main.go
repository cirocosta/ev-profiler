package main

import (
	"context"
	"fmt"
	"os"
	"runtime"
	"runtime/debug"
	"runtime/metrics"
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
	f, err := os.Create("assist.trace")
	if err != nil {
		panic(err)
	}
	s := []metrics.Sample{{Name: "/cpu/classes/gc/mark/assist:cpu-seconds"}}
	metrics.Read(s)
	before := s[0].Value.Float64()
	if err = trace.Start(f); err != nil {
		panic(err)
	}
	var wg sync.WaitGroup
	for g := range 2 {
		wg.Add(1)
		go func() {
			defer wg.Done()
			trace.WithRegion(context.Background(), "allocate", func() {
				for n := range 200000 {
					retained[g][n%1024] = &node{data: [240]byte{byte(n)}}
				}
			})
		}()
	}
	wg.Wait()
	trace.Stop()
	if err = f.Close(); err != nil {
		panic(err)
	}
	metrics.Read(s)
	fmt.Printf("assist CPU seconds delta %.9f\n", s[0].Value.Float64()-before)
	runtime.KeepAlive(retained)
}

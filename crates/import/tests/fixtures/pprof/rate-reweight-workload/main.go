// Disposable diagnostic control, not a recommended way to configure a service.
// Deliberately violates the runtime's lifetime-constant rate assumption to
// show export-time reweighting. Run in an empty scratch directory only.
package main

import (
	"fmt"
	"os"
	"runtime"
	"runtime/debug"
	"runtime/pprof"
)

var retained []byte

//go:noinline
func retainExactlyOne() {
	retained = make([]byte, 1024)
	retained[0] = 1
}

func rawTarget() [4]int64 {
	n, _ := runtime.MemProfile(nil, true)
	var r []runtime.MemProfileRecord
	for {
		r = make([]runtime.MemProfileRecord, n+50)
		var ok bool
		n, ok = runtime.MemProfile(r, true)
		if ok {
			r = r[:n]
			break
		}
	}
	var totals [4]int64
	for _, row := range r {
		frames := runtime.CallersFrames(row.Stack())
		for {
			f, more := frames.Next()
			if f.Function == "main.retainExactlyOne" {
				totals[0] += row.AllocObjects
				totals[1] += row.AllocBytes
				totals[2] += row.InUseObjects()
				totals[3] += row.InUseBytes()
				break
			}
			if !more {
				break
			}
		}
	}
	return totals
}

func save(name string, rate int) {
	runtime.MemProfileRate = rate // Deliberately violates the documented once-at-startup rule in this disposable control.
	before := rawTarget()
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
	after := rawTarget()
	want := [4]int64{1, 1024, 1, 1024}
	if before != want || after != want {
		panic(fmt.Sprintf("%s: raw before %v after %v, want %v", name, before, after, want))
	}
	fmt.Printf("%s rate=%d raw=%v (before and after)\n", name, rate, before)
}

func main() {
	runtime.MemProfileRate = 1
	debug.SetGCPercent(-1)
	retainExactlyOne()
	runtime.GC()
	runtime.GC()
	runtime.GC()
	save("original", 1)
	save("changed", 4096)
	save("restored", 1)
	runtime.KeepAlive(retained)
}

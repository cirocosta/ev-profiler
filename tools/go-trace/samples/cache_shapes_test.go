package main

import (
	"fmt"
	"io"
	"testing"

	"golang.org/x/exp/trace"
)

// Adversarial encode-only control: each native handle is distinct, even
// though its frame depth is modest. Cache initialization and lookups cannot
// hide behind the decoder in this benchmark.
func BenchmarkStackCacheDistinct(b *testing.B) {
	for _, depth := range []int{1, 8} {
		stacks := make([]trace.Stack, 4096)
		for i := range stacks {
			frames := make([]trace.StackFrame, depth)
			for j := range frames {
				frames[j] = trace.StackFrame{PC: uint64(i*depth + j + 1), Func: fmt.Sprintf("owned.f%d", i*depth+j), File: "owned/replay.go", Line: uint64(j + 1)}
			}
			stacks[i] = trace.MakeStack(frames)
		}
		for _, source := range []bool{false, true} {
			for _, cached := range []bool{false, true} {
				b.Run(fmt.Sprintf("depth=%d/source=%v/cache=%v", depth, source, cached), func(b *testing.B) {
					b.ReportAllocs()
					for range b.N {
						e := newExporter(source, maxBytes)
						var c stackCache
						var frames []trace.StackFrame
						for i, stack := range stacks {
							if cached {
								if err := c.sample(e, 1, 1, trace.Time(i), stack); err != nil {
									b.Fatal(err)
								}
							} else {
								for frame := range stack.Frames() {
									frames = append(frames, frame)
								}
								if err := e.sample(1, 1, trace.Time(i), frames); err != nil {
									b.Fatal(err)
								}
								clear(frames)
								frames = frames[:0]
							}
						}
						if err := e.out.writeTo(io.Discard); err != nil {
							b.Fatal(err)
						}
						b.SetBytes(int64(e.out.used))
					}
				})
			}
		}
	}
}

package main

import (
	"bytes"
	"fmt"
	"strings"
	"testing"

	"golang.org/x/exp/trace"
)

func TestStackCachePreservesOutputAndContext(t *testing.T) {
	// A suffix spans several output slabs; on a hit the destination may
	// start in the same slab as the final source bytes.
	frames := make([]trace.StackFrame, 20)
	for i := range frames {
		frames[i] = trace.StackFrame{PC: uint64(i + 1), Func: strings.Repeat("a", 8192), File: "owned/source.go", Line: uint64(i + 1)}
	}
	stacks := []trace.Stack{trace.MakeStack(frames), trace.NoStack, trace.MakeStack([]trace.StackFrame{{PC: 8}})}
	for _, source := range []bool{false, true} {
		t.Run(fmt.Sprint(source), func(t *testing.T) {
			base, want := newExporter(source, maxBytes), newExporter(source, maxBytes)
			var cache stackCache
			for i, stack := range []trace.Stack{stacks[0], stacks[1], stacks[2], stacks[0], stacks[1], stacks[2], stacks[0]} {
				var f []trace.StackFrame
				for frame := range stack.Frames() {
					f = append(f, frame)
				}
				m, g, at := trace.ThreadID(i+1), trace.GoID(i+2), trace.Time(100+i)
				if err := base.sample(m, g, at, f); err != nil {
					t.Fatal(err)
				}
				if err := cache.sample(want, m, g, at, stack); err != nil {
					t.Fatal(err)
				}
			}
			var a, b bytes.Buffer
			if err := base.out.writeTo(&a); err != nil {
				t.Fatal(err)
			}
			if err := want.out.writeTo(&b); err != nil {
				t.Fatal(err)
			}
			if !bytes.Equal(a.Bytes(), b.Bytes()) || want.samples != 7 || want.withStack != 5 || len(cache.entries) != 1 || len(want.tracks) != 7 {
				t.Fatal("cache did not preserve sample bytes, counts or context")
			}
			// Synchronization must immediately release all cached Stack handles.
			cache.reset()
			if len(cache.entries) != 0 {
				t.Fatal("cached reader identities survived reset")
			}
		})
	}
}

func TestStackCacheBoundAndValidation(t *testing.T) {
	e := newExporter(false, maxBytes)
	var cache stackCache
	root := trace.MakeStack([]trace.StackFrame{{PC: 1, Func: "owned.first"}, {PC: 2, Func: "owned.root"}})
	for i := range 2 {
		if err := cache.sample(e, 1, 1, trace.Time(i), root); err != nil {
			t.Fatal(err)
		}
	}
	for i := range maxStackCache {
		stack := trace.MakeStack([]trace.StackFrame{{PC: 1, Func: fmt.Sprintf("owned.f%d", i)}, {PC: 2, Func: "owned.root"}})
		if err := cache.sample(e, 1, 1, trace.Time(i), stack); err != nil {
			t.Fatal(err)
		}
	}
	if len(cache.entries) != maxStackCache || e.samples != maxStackCache+2 {
		t.Fatal("cache bound or fallback failed")
	}
	// Same PC and numeric stack ID in a different table is not a cache hit.
	bad := trace.MakeStack([]trace.StackFrame{{PC: 1, Func: "[unknown]"}})
	if err := cache.sample(e, 1, 1, 200, bad); err == nil || !strings.Contains(err.Error(), "ambiguous") {
		t.Fatalf("invalid stack accepted: %v", err)
	}
}

func TestCachedSuffixOutputLimit(t *testing.T) {
	stack := trace.MakeStack([]trace.StackFrame{{PC: 1, Func: "owned.f"}, {PC: 2, Func: "owned.root"}})
	e := newExporter(false, maxBytes)
	var cache stackCache
	if err := cache.sample(e, 1, 1, 1, stack); err != nil {
		t.Fatal(err)
	}
	if err := cache.sample(e, 1, 1, 2, stack); err != nil {
		t.Fatal(err)
	}
	limited := newExporter(false, e.out.used-1)
	cache = stackCache{}
	if err := cache.sample(limited, 1, 1, 1, stack); err != nil {
		t.Fatal(err)
	}
	if err := cache.sample(limited, 1, 1, 2, stack); err == nil || !strings.Contains(err.Error(), "output byte limit") {
		t.Fatalf("cached suffix bypassed limit: %v", err)
	}
	if limited.samples != 1 || limited.out.used > limited.out.limit {
		t.Fatal("invalid count or output bound")
	}
}

func TestStackCacheStopsUnproductiveGeneration(t *testing.T) {
	e := newExporter(false, maxBytes)
	var c stackCache
	for i := range stackCacheProbe {
		shallow := trace.MakeStack([]trace.StackFrame{{PC: 1, Func: "owned.shallow"}})
		if err := c.sample(e, 1, 1, trace.Time(i), shallow); err != nil {
			t.Fatal(err)
		}
	}
	if c.entries != nil || c.disabled {
		t.Fatal("shallow stack allocated a cache")
	}
	for i := range stackCacheProbe {
		stack := trace.MakeStack([]trace.StackFrame{{PC: 1, Func: fmt.Sprintf("owned.f%d", i)}, {PC: 2, Func: "owned.root"}})
		if err := c.sample(e, 1, 1, trace.Time(i+stackCacheProbe), stack); err != nil {
			t.Fatal(err)
		}
	}
	if !c.disabled || len(c.entries) != 0 {
		t.Fatal("unproductive generation kept references")
	}
	c.reset()
	stack := trace.MakeStack([]trace.StackFrame{{PC: 1, Func: "owned.new"}, {PC: 2, Func: "owned.root"}})
	for i := range 2 {
		if err := c.sample(e, 1, 1, trace.Time(i+2*stackCacheProbe), stack); err != nil {
			t.Fatal(err)
		}
	}
	if c.disabled || !c.hit || len(c.entries) != 1 {
		t.Fatal("next generation did not re-enable cache")
	}
}

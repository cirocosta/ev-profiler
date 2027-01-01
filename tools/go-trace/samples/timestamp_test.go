package main

import (
	"bytes"
	"fmt"
	"math"
	"math/rand"
	"testing"

	"golang.org/x/exp/trace"
)

func TestAppendTimeExactDecimal(t *testing.T) {
	values := []int64{0, 1, 9, 10, 99, 100, 999, 1000, 999999, 1000000, 999999999, 1000000000, 1000000001, 11490472200008448, math.MaxInt64}
	// All fractional digit positions and carry boundaries.
	for p := int64(1); p <= 1_000_000_000; p *= 10 {
		for _, x := range []int64{p - 1, p, p + 1} {
			values = append(values, x, math.MaxInt64-x)
		}
	}
	rng := rand.New(rand.NewSource(0))
	for range 10000 {
		values = append(values, rng.Int63())
	}
	for _, value := range values {
		want := fmt.Sprintf("prefix:%d.%09d", value/1_000_000_000, value%1_000_000_000)
		var buffer [64]byte
		got := appendTime(append(buffer[:0], "prefix:"...), trace.Time(value))
		if !bytes.Equal(got, []byte(want)) {
			t.Fatalf("%d: got %q want %q", value, got, want)
		}
	}
}

var timestampSink byte

func BenchmarkAppendTime(b *testing.B) {
	var buffer [32]byte
	var state int64 = 11490472200008448
	b.ReportAllocs()
	for range b.N {
		state = (state + 512) & math.MaxInt64
		got := appendTime(buffer[:0], trace.Time(state))
		timestampSink ^= got[len(got)-1]
	}
}

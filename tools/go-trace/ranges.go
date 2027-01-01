package main

// Encoded events are kept by offsets, not separately allocated byte slices.
type eventRange struct {
	chunk, start, end uint32
}

const eventRangeBlockSize = 4096

// All but the final block have a fixed number of entries. Keep the first
// block separate and grow it lazily for small traces; subsequent blocks
// allocate their capacity once, without moving previously encoded ranges.
// Clearing an incomplete interval leaves its ordinal reserved.
type eventRanges struct {
	first []eventRange
	rest  [][]eventRange
}

func (r *eventRanges) len() int {
	if n := len(r.rest); n != 0 {
		return n*eventRangeBlockSize + len(r.rest[n-1])
	}
	return len(r.first)
}

func (r *eventRanges) append(e eventRange) {
	if len(r.first) < eventRangeBlockSize {
		r.first = append(r.first, e)
		return
	}
	last := len(r.rest) - 1
	if last < 0 || len(r.rest[last]) == eventRangeBlockSize {
		r.rest = append(r.rest, make([]eventRange, 0, eventRangeBlockSize))
		last++
	}
	r.rest[last] = append(r.rest[last], e)
}

func (r *eventRanges) block(i int) []eventRange {
	if i == 0 {
		return r.first
	}
	return r.rest[i-1]
}

// Zero the same consecutive ordinals that the contiguous slice held, even
// when the incomplete state stack begins in one block and ends in another.
func (r *eventRanges) discard(first, count int) {
	for count != 0 {
		block := r.block(first / eventRangeBlockSize)
		offset := first % eventRangeBlockSize
		n := min(count, eventRangeBlockSize-offset)
		clear(block[offset : offset+n])
		first += n
		count -= n
	}
}

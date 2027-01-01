// Package traceinput preserves the native reader and verifies physical
// exhaustion before a converter publishes buffered results.
package traceinput

import (
	"bufio"
	"errors"
	"io"

	"golang.org/x/exp/trace"
)

// x/exp may propagate io.EOF from inside an invalid batch. Track actual
// stream exhaustion rather than accepting every reader EOF as healthy.
// Normalize a final read returning both data and EOF so buffered bytes
// cannot establish exhaustion before they have been consumed.
type eofReader struct {
	source             io.Reader
	pending, exhausted bool
}

func (r *eofReader) Read(p []byte) (int, error) {
	if r.pending || r.exhausted {
		r.exhausted = true
		return 0, io.EOF
	}
	n, err := r.source.Read(p)
	if err == io.EOF {
		if n > 0 {
			r.pending = true
			return n, nil
		}
		r.exhausted = true
	}
	return n, err
}

// Input exposes the existing byte budget and tracks the reader's EOF.
// Check N after each event and call CheckEOF only after the native reader
// returns io.EOF. An Input must not be copied after Open.
type Input struct {
	io.LimitedReader
	end      eofReader
	buffered *bufio.Reader
}

// Open creates the native reader over the bounded, tracked input.
func Open(in io.Reader, maxBytes int64) (*Input, *trace.Reader, error) {
	input := &Input{LimitedReader: io.LimitedReader{R: in, N: maxBytes + 1}}
	input.end.source = &input.LimitedReader
	// The pinned trace reader calls bufio.NewReader. Reuse the same
	// default-sized buffer so we can inspect unread buffered bytes.
	input.buffered = bufio.NewReader(&input.end)
	reader, err := trace.NewReader(input.buffered)
	return input, reader, err
}

// CheckEOF rejects an EOF originating inside a batch rather than at the
// end of the input stream. It does not replace the byte-limit check.
func (i *Input) CheckEOF() error {
	if !i.end.exhausted || i.buffered.Buffered() != 0 {
		return errors.New("Go trace reader stopped before stream exhaustion")
	}
	return nil
}

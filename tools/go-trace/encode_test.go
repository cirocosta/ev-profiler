package main

import (
	"bytes"
	"encoding/json"
	"fmt"
	"strings"
	"testing"

	"golang.org/x/exp/trace"
)

// Independent reference keeps the previous JSON Number field shape.
func referenceEvent(e event, at trace.Time, present bool) ([]byte, error) {
	var ts json.Number
	if present {
		ts = json.Number(fmt.Sprintf("%d.%03d", at/1000, at%1000))
	}
	return json.Marshal(struct {
		Phase    string      `json:"ph"`
		PID      int         `json:"pid"`
		G        trace.GoID  `json:"tid"`
		Time     json.Number `json:"ts,omitempty"`
		Name     string      `json:"name,omitempty"`
		Category string      `json:"cat,omitempty"`
		Scope    string      `json:"s,omitempty"`
		Args     any         `json:"args,omitempty"`
	}{e.Phase, e.PID, e.G, ts, e.Name, e.Category, e.Scope, e.Args})
}

func TestAppendEventMatchesStandardJSON(t *testing.T) {
	var ascii []string
	for i := 0; i < 128; i++ {
		ascii = append(ascii, string(rune(i)))
	}
	names := append(ascii, "", "compute", "quote\"slash\\", "é🚀", "\u2028\u2029", "<tag>&", "bad\xff")
	args := []any{nil, regionArgs{TaskID: 0}, regionArgs{TaskID: ^trace.TaskID(0)}, &regionArgs{TaskID: 0}, &regionArgs{TaskID: ^trace.TaskID(0)}, wakeArgs{WakerID: 0}, wakeArgs{WakerID: trace.NoGoroutine}, threadNameArgs{Name: "Goroutine"}, threadNameArgs{Name: "<&>\u2028"}, &sourceArgs{File: "file.go", Line: ^uint32(0)}, &sourceArgs{File: "quote\"<&>", Line: 1}, map[string]int{"other": -1}, (*regionArgs)(nil), (*sourceArgs)(nil)}
	times := []trace.Time{-1, 0, 1, 999, 1000, 9_007_199_254_740_993, 1<<63 - 1}
	for _, name := range names {
		for _, arg := range args {
			for _, at := range times {
				e := event{Phase: "B", PID: 1, G: trace.GoID(-1), Name: name, Category: "go.region", Args: arg}
				if at >= 0 {
					e.Time = timestamp(at)
				}
				want, err := referenceEvent(e, at, at >= 0)
				got, actual := appendEvent([]byte("prefix"), e)
				if (err != nil) != (actual != nil) {
					t.Fatalf("name=%q args=%#v time=%d: standard %v, fast %v", name, arg, at, err, actual)
				}
				if err == nil && !bytes.Equal(got, append([]byte("prefix"), want...)) {
					t.Fatalf("name=%q args=%#v time=%d: got %q want %q", name, arg, at, got, want)
				}
			}
		}
	}
}

func TestEventSlabsPreserveRangesAndBudget(t *testing.T) {
	c := newConverter(options{})
	var want [][]byte
	for _, name := range []string{"short", strings.Repeat("x", 100<<10), "\u2028<&", "last"} {
		e := event{Phase: "B", PID: 1, G: 7, Name: name, Time: timestamp(1001), Args: regionArgs{TaskID: 0}}
		data, err := json.Marshal(e)
		if err != nil {
			t.Fatal(err)
		}
		if err := c.emit(e); err != nil {
			t.Fatal(err)
		}
		want = append(want, data)
	}
	if len(c.chunks) < 2 {
		t.Fatal("large event did not create a new slab")
	}
	for i := range c.events.len() {
		r := c.events.at(i)
		if got := c.chunks[r.chunk][r.start:r.end]; !bytes.Equal(got, want[i]) {
			t.Fatalf("range %d does not match", i)
		}
	}
	e := event{Phase: "E", PID: 1, G: 7, Time: timestamp(1002)}
	data, err := json.Marshal(e)
	if err != nil {
		t.Fatal(err)
	}
	c.remaining = len(data) + 1
	if err := c.emit(e); err != nil || c.remaining != 0 {
		t.Fatalf("exact fit: %v, remaining=%d", err, c.remaining)
	}
	prior := c.events.len()
	if err := c.emit(e); err == nil || c.events.len() != prior {
		t.Fatal("over-budget event was retained")
	}
}
func FuzzAppendEventMatchesStandardJSON(f *testing.F) {
	f.Add("plain", "go.region", uint64(0), true, int64(0), uint64(0), uint8(0))
	f.Add("quotes\"<>\u2028", "unicode🚀", uint64(1<<63-1), true, int64(-1), ^uint64(0), uint8(1))
	f.Add("invalid\xff", "control\x00", uint64(1), false, int64(1<<63-1), uint64(1), uint8(2))
	f.Add("source", "file\"🚀.go", uint64(100), true, int64(7), uint64(9), uint8(3))
	f.Add("phase=work dispatch", "go.log", uint64(1<<63-1), true, int64(7), ^uint64(0), uint8(132))
	f.Add("phase=é<&", "go.log", uint64(100), true, int64(8), uint64(1<<40), uint8(132))
	f.Fuzz(func(t *testing.T, name, cat string, raw uint64, present bool, g int64, id uint64, kind uint8) {
		if len(name) > 4096 || len(cat) > 4096 {
			t.Skip()
		}
		var args any
		switch kind % 6 {
		case 0:
			args = regionArgs{TaskID: trace.TaskID(id)}
		case 1:
			args = wakeArgs{WakerID: trace.GoID(g)}
		case 2:
			args = threadNameArgs{Name: name}
		case 3:
			args = &sourceArgs{File: cat, Line: uint32(id)}
		case 4:
			args = &regionArgs{TaskID: trace.TaskID(id)}
		}
		at := trace.Time(raw & ((1 << 63) - 1))
		e := event{Phase: "B", PID: 1, G: trace.GoID(g), Name: name, Category: cat, Args: args}
		if kind&0x80 != 0 {
			e.Phase, e.Scope = "i", "t"
		}
		if present {
			e.Time = timestamp(at)
		}
		want, err := referenceEvent(e, at, present)
		got, actual := appendEvent(nil, e)
		if (err != nil) != (actual != nil) || (err == nil && !bytes.Equal(want, got)) {
			t.Fatalf("standard=%q err=%v fast=%q err=%v", want, err, got, actual)
		}
	})
}

func TestEscapedEventExpansionCannotSpendOutputBudget(t *testing.T) {
	c := newConverter(options{})
	if err := c.emit(event{Phase: "B", G: 7, Name: "before"}); err != nil {
		t.Fatal(err)
	}
	prior := c.events.at(0)
	before := bytes.Clone(c.chunks[prior.chunk][prior.start:prior.end])
	c.remaining = 20000
	// The raw name fits, but default JSON HTML escaping expands it 6x.
	if err := c.emit(event{Phase: "B", G: 7, Name: strings.Repeat("<", 10000)}); err == nil {
		t.Fatal("escaped event over budget was accepted")
	}
	if c.events.len() != 1 || c.remaining != 20000 || !bytes.Equal(before, c.chunks[prior.chunk][prior.start:prior.end]) {
		t.Fatal("over-budget fallback changed committed output")
	}
}

func TestSourceScratchIsNotRetainedOrAliased(t *testing.T) {
	c := newConverter(options{})
	for _, file := range []string{"first.go", "second.go"} {
		if err := c.emitSource(event{Phase: "B", G: 7, Name: "work"}, file, 9); err != nil {
			t.Fatal(err)
		}
		if c.sourceScratch != (sourceArgs{}) {
			t.Fatal("source scratch retains the reader's string")
		}
	}
	for i, want := range []string{"first.go", "second.go"} {
		r := c.events.at(i)
		if !bytes.Contains(c.chunks[r.chunk][r.start:r.end], []byte(want)) {
			t.Fatalf("stored event %d lost source %s", i, want)
		}
	}
	c.remaining = 1
	if err := c.emitSource(event{Phase: "B", G: 7, Name: "work"}, "failed.go", 9); err == nil || c.sourceScratch != (sourceArgs{}) {
		t.Fatal("source scratch retained on failure")
	}
}

func TestTaskScratchDoesNotAliasPreviousPoint(t *testing.T) {
	c := newConverter(options{})
	for i, id := range []trace.TaskID{0, 1 << 40, ^trace.TaskID(0)} {
		e := event{Phase: "i", Scope: "t", G: 7, Time: timestamp(1001), Name: "phase=é<&", Category: "go.log"}
		if err := c.emitTask(e, id); err != nil {
			t.Fatal(err)
		}
		if c.taskScratch != (regionArgs{}) {
			t.Fatal("task scratch not cleared")
		}
		e.PID, e.Args = 1, regionArgs{TaskID: id}
		want, err := json.Marshal(e)
		if err != nil {
			t.Fatal(err)
		}
		r := c.events.at(i)
		if got := c.chunks[r.chunk][r.start:r.end]; !bytes.Equal(got, want) {
			t.Fatalf("point %d: got %s want %s", i, got, want)
		}
	}
	// The previous output must still contain its original ID after reuse.
	for i, id := range []trace.TaskID{0, 1 << 40, ^trace.TaskID(0)} {
		r := c.events.at(i)
		var got struct{ Args regionArgs }
		if err := json.Unmarshal(c.chunks[r.chunk][r.start:r.end], &got); err != nil || got.Args.TaskID != id {
			t.Fatalf("point %d lost task: %+v %v", i, got, err)
		}
	}
	c.remaining = 1
	if err := c.emitTask(event{Phase: "i", Scope: "t", G: 7, Name: "failed"}, 1<<40); err == nil || c.taskScratch != (regionArgs{}) {
		t.Fatal("task scratch retained on failure")
	}
}

// Exercise every typed string position with the same reusable destination.
// In particular JSON's invalid-UTF8 replacement differs from Go quoting;
// actual U+FFFD and valid non-ASCII text must not be escaped or replaced.
func TestEscapedEventFieldsMatchStandardJSONWithReuse(t *testing.T) {
	values := []string{
		"", "plain", "quote\"slash\\forward/", "x\x00\b\f\n\r\ty",
		"<tag>&", "\u2028\u2029", "\x7f", "é🚀\u0085\ufffd",
		"bad\xff\xfe", "\xc0\xaf", "\xed\xa0\x80", "\xf4\x90\x80\x80",
		"\xe2\x80", "\xf0\x9f\x9a", "é\xff🚀\ufffd<&\u2029",
		strings.Repeat("quoted\"<&>é🚀\u2028\x00", 4096),
	}
	for i := range 256 {
		values = append(values, string([]byte{byte(i)}))
	}
	fields := []struct {
		name string
		set  func(*event, string)
	}{
		{"phase", func(e *event, s string) { e.Phase = s }},
		{"name", func(e *event, s string) { e.Name = s }},
		{"category", func(e *event, s string) { e.Category = s }},
		{"scope", func(e *event, s string) { e.Scope = s }},
		{"thread name", func(e *event, s string) { e.Args = threadNameArgs{Name: s} }},
		{"source file", func(e *event, s string) { e.Args = &sourceArgs{File: s, Line: ^uint32(0)} }},
	}
	const prefix = "prefix\x00:"
	const at trace.Time = 9_007_199_254_740_993
	scratch := make([]byte, 0, 1024)
	check := func(label string, e event) {
		t.Helper()
		want, err := referenceEvent(e, at, true)
		got, actual := appendEvent(append(scratch[:0], prefix...), e)
		if (err == nil) != (actual == nil) {
			t.Fatalf("%s: standard error %v, actual %v", label, err, actual)
		}
		if err != nil {
			if err.Error() != actual.Error() {
				t.Fatalf("%s: standard error %v, actual %v", label, err, actual)
			}
			return
		}
		if len(got) < len(prefix) || string(got[:len(prefix)]) != prefix || !bytes.Equal(got[len(prefix):], want) {
			t.Fatalf("%s: mismatch (encoded length %d, want %d including prefix)", label, len(got), len(want)+len(prefix))
		}
		scratch = got[:0]
	}
	base := event{Phase: "B", PID: 1, G: 7, Time: timestamp(at), Name: "work", Category: "go.region", Scope: "t", Args: &regionArgs{TaskID: ^trace.TaskID(0)}}
	for i, value := range values {
		for _, field := range fields {
			e := base
			field.set(&e, value)
			check(fmt.Sprintf("%s/%d", field.name, i), e)
		}
		// Return to a short plain event between escaped/large cases to check
		// that no stale bytes from the previous append become part of it.
		check("plain after escaped", base)
	}
	mixed := "\xff\ufffdé<🚀>&\u2028\u2029\x7f\x00"
	e := base
	e.Phase, e.Name, e.Category, e.Scope = mixed, mixed, mixed, mixed
	for _, args := range []any{
		nil, regionArgs{TaskID: 0}, &regionArgs{TaskID: ^trace.TaskID(0)},
		wakeArgs{WakerID: trace.NoGoroutine}, threadNameArgs{Name: mixed},
		&sourceArgs{File: mixed, Line: ^uint32(0)}, (*regionArgs)(nil), (*sourceArgs)(nil),
		// These unknown shapes must retain standard encoder behavior.
		&threadNameArgs{Name: mixed}, (*wakeArgs)(nil), map[string]string{"key<&": mixed},
		func() {}, make(chan int),
	} {
		e.Args = args
		check(fmt.Sprintf("mixed/%T", args), e)
	}
	check("plain after unsupported", base)
}

func TestEscapedEventSizeAndScratchPreserveCommittedRanges(t *testing.T) {
	c := newConverter(options{})
	large := event{Phase: "B", PID: 1, G: 7, Time: timestamp(1001), Name: strings.Repeat("<🚀\n", 12000), Args: regionArgs{TaskID: 1}}
	small := event{Phase: "B", PID: 1, G: 7, Time: timestamp(1002), Name: "work<&>é🚀\u2028", Args: &sourceArgs{File: "file<&>\u2029.go", Line: 9}}
	var want [][]byte
	store := func(e event) {
		t.Helper()
		b, err := json.Marshal(e)
		if err != nil {
			t.Fatal(err)
		}
		if err := c.emit(e); err != nil {
			t.Fatal(err)
		}
		want = append(want, b)
	}
	checkRanges := func() {
		t.Helper()
		if c.events.len() != len(want) {
			t.Fatalf("stored %d events, want %d", c.events.len(), len(want))
		}
		for i, b := range want {
			r := c.events.at(i)
			if got := c.chunks[r.chunk][r.start:r.end]; !bytes.Equal(got, b) {
				t.Fatalf("committed range %d changed", i)
			}
		}
	}
	store(small)
	store(large)
	if c.scratch != nil {
		t.Fatalf("large escaped event retained %d bytes of scratch", cap(c.scratch))
	}
	store(small)
	if cap(c.scratch) > 64<<10 {
		t.Fatalf("small escaped event retained %d bytes of scratch", cap(c.scratch))
	}
	checkRanges()

	// Raw input fits, but encoded expansion does not. Neither committed
	// ranges nor byte-budget accounting may be modified on rejection.
	c.remaining = 20000
	tooLarge := event{Phase: "B", G: 7, Name: strings.Repeat("<", 10000)}
	if err := c.emit(tooLarge); err == nil || c.remaining != 20000 {
		t.Fatalf("escaped expansion accepted: %v, remaining=%d", err, c.remaining)
	}
	for _, rejected := range []event{
		{Phase: "B", G: 7, Name: "bad\xff"},
		{Phase: "B", G: 7, Name: "bad<&>", Args: func() {}},
	} {
		if err := c.emit(rejected); err == nil || c.remaining != 20000 {
			t.Fatalf("invalid event accepted: %v, remaining=%d", err, c.remaining)
		}
	}
	checkRanges()
	b, err := json.Marshal(small)
	if err != nil {
		t.Fatal(err)
	}
	c.remaining = len(b) + 1
	store(small)
	if c.remaining != 0 {
		t.Fatalf("escaped exact fit left %d bytes", c.remaining)
	}
	if err := c.emit(small); err == nil {
		t.Fatal("another event spent exhausted budget")
	}
	checkRanges()
}

func TestWarmedEscapedTypedEventsDoNotAllocate(t *testing.T) {
	const mixed = "phase=work \"<🚀>&\u2028\u2029\t"
	for _, tc := range []struct {
		name string
		emit func(*converter) error
	}{
		{"task", func(c *converter) error {
			return c.emitTask(event{Phase: "i", Scope: "t", G: 7, Time: timestamp(1001), Name: mixed, Category: "go.log"}, 1<<40)
		}},
		{"source", func(c *converter) error {
			return c.emitSource(event{Phase: "B", G: 7, Time: timestamp(1001), Name: mixed, Category: "go.syscall"}, "file<&>é\u2029.go", 9)
		}},
	} {
		t.Run(tc.name, func(t *testing.T) {
			c := newConverter(options{})
			c.chunks = [][]byte{make([]byte, 0, 1024)}
			c.events.first = make([]eventRange, 0, 4)
			c.scratch = make([]byte, 0, 512)
			allocs := testing.AllocsPerRun(1000, func() {
				c.chunks[0] = c.chunks[0][:0]
				c.events.first = c.events.first[:0]
				c.remaining = maxBytes - len(header) - len(footer)
				if err := tc.emit(c); err != nil {
					panic(err)
				}
			})
			if allocs != 0 {
				t.Fatalf("warmed escaped event allocated %.2f times per record", allocs)
			}
		})
	}
}

// Reference for the fast-path eligibility predicate, not JSON validity:
// DEL and all non-ASCII bytes deliberately fall back to the string encoder.
func scalarPlainJSON(s string) bool {
	for i := 0; i < len(s); i++ {
		if s[i] < ' ' || s[i] > '~' || strings.ContainsRune("\"\\<>&", rune(s[i])) {
			return false
		}
	}
	return true
}

func TestPlainJSONEveryByteAcrossWordBoundaries(t *testing.T) {
	for _, n := range []int{0, 1, 7, 8, 9, 15, 16, 17, 23, 24, 31, 32, 33, 64, 65} {
		for _, fill := range []byte{' ', 'A', '~'} {
			s := bytes.Repeat([]byte{fill}, n)
			if !plainJSON(string(s)) {
				t.Fatalf("plain fill %#x length %d rejected", fill, n)
			}
			for i := range s {
				for b := 0; b < 256; b++ {
					s[i] = byte(b)
					v := string(s)
					if got, want := plainJSON(v), scalarPlainJSON(v); got != want {
						t.Fatalf("length %d fill %#x index %d byte %#x: got %v want %v", n, fill, i, b, got, want)
					}
				}
				s[i] = fill
			}
		}
	}
	// A carry or borrow across byte lanes cannot hide a disallowed byte.
	buf := bytes.Repeat([]byte{'A'}, 24)
	for _, i := range []int{6, 7, 8, 14, 15, 16} {
		for a := 0; a < 256; a++ {
			for b := 0; b < 256; b++ {
				buf[i], buf[i+1] = byte(a), byte(b)
				s := string(buf)
				if got, want := plainJSON(s), scalarPlainJSON(s); got != want {
					t.Fatalf("index %d pair %#x %#x: got %v want %v", i, a, b, got, want)
				}
			}
		}
		buf[i], buf[i+1] = 'A', 'A'
	}
}

// Exercise converter-local source eligibility across repeated and alternating
// keys, not just the stateless appendEvent encoder.
func TestSourceFileSequenceMatchesStandardJSON(t *testing.T) {
	c := newConverter(options{sourceLines: true})
	const a = "/src/a.go"
	const b = "/src/b.go"
	const third = "/src/c.go"
	long := strings.Repeat("x", 257)
	paths := []string{
		a, b, a, b, b, third, a, third, b,
		"/src/<.go", "/src/\\.go", "/src/\".go", "/src/\xff.go", "/src/\x00.go",
		a, b, "/src/é.go", "/src/\u2028.go", a, b,
		long, long, long[:256], long[:128], long[:127],
		long[:256], long[:256] + "<", a, b, a,
		"", "", b,
	}
	var want [][]byte
	const at trace.Time = 9_007_199_254_740_993
	for i, file := range paths {
		e := event{Phase: "B", G: 7, Name: "work", Time: timestamp(at)}
		line := uint32(i + 1)
		if err := c.emitSource(e, file, line); err != nil {
			t.Fatal(err)
		}
		e.PID, e.Args = 1, &sourceArgs{File: file, Line: line}
		standard, err := referenceEvent(e, at, true)
		if err != nil {
			t.Fatal(err)
		}
		want = append(want, standard)
	}
	// Inspect all stored events after the repeated keys have been replaced;
	// previous events must not reflect later scratch or cache mutations.
	for i, standard := range want {
		r := c.events.at(i)
		if got := c.chunks[r.chunk][r.start:r.end]; !bytes.Equal(got, standard) {
			t.Fatalf("source event %d: got %q want %q", i, got, standard)
		}
	}
}

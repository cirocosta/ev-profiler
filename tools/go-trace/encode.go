package main

import (
	"encoding/json"
	"strconv"
	"unicode/utf8"

	"golang.org/x/exp/trace"
)

// A byte-indexed table makes eligibility a single bounded lookup per
// byte. The table is initialized once and contains no heap-owned data.
var plainJSONByte = func() (allowed [256]bool) {
	for b := ' '; b <= '~'; b++ {
		allowed[b] = true
	}
	for _, b := range []byte{'"', '\\', '<', '>', '&'} {
		allowed[b] = false
	}
	return allowed
}()

// These strings can be copied verbatim into a JSON string.
func plainJSON(s string) bool {
	for i := range len(s) {
		if !plainJSONByte[s[i]] {
			return false
		}
	}
	return true
}

func appendPlainJSON(dst []byte, s string) []byte {
	dst = append(dst, '"')
	dst = append(dst, s...)
	return append(dst, '"')
}

// Match the string representation of encoding/json.Marshal, including its
// default HTML escaping. Keep the common ASCII copy unchanged and append
// escaped valid UTF-8 to scratch. Malformed strings use the standard encoder
// because different Go JSON implementations represent replacements differently.
func appendJSONString(dst []byte, s string) []byte {
	if plainJSON(s) {
		return appendPlainJSON(dst, s)
	}
	if !utf8.ValidString(s) {
		data, _ := json.Marshal(s) // A string always encodes successfully.
		return append(dst, data...)
	}
	return appendEscapedJSON(dst, s)
}

func appendEscapedJSON(dst []byte, s string) []byte {
	const hex = "0123456789abcdef"
	dst = append(dst, '"')
	start := 0
	for i := 0; i < len(s); {
		b := s[i]
		if b < utf8.RuneSelf {
			if b >= 0x20 && b != '"' && b != '\\' && b != '<' && b != '>' && b != '&' {
				i++
				continue
			}
			dst = append(dst, s[start:i]...)
			switch b {
			case '"', '\\':
				dst = append(dst, '\\', b)
			case '\b':
				dst = append(dst, `\b`...)
			case '\f':
				dst = append(dst, `\f`...)
			case '\n':
				dst = append(dst, `\n`...)
			case '\r':
				dst = append(dst, `\r`...)
			case '\t':
				dst = append(dst, `\t`...)
			default:
				dst = append(dst, '\\', 'u', '0', '0', hex[b>>4], hex[b&15])
			}
			i++
		} else {
			r, n := utf8.DecodeRuneInString(s[i:])
			if r != '\u2028' && r != '\u2029' {
				i += n
				continue
			}
			dst = append(dst, s[start:i]...)
			dst = append(dst, '\\', 'u', '2', '0', '2', hex[r&15])
			i += n
		}
		start = i
	}
	dst = append(dst, s[start:]...)
	return append(dst, '"')
}

func appendStandardEvent(dst []byte, e event) ([]byte, error) {
	data, err := json.Marshal(e)
	if err != nil {
		return nil, err
	}
	// The converter supplies empty scratch; keep Marshal's result directly
	// so a large fallback event isn't copied a second time before budget validation.
	if len(dst) == 0 {
		return data, nil
	}
	return append(dst, data...), nil
}

// The hot path has a fixed shape. Field order, omission rules and signed
// integer types match the event's JSON tags. Only the known argument
// types are written here; all other shapes use the standard encoder.
func appendEvent(dst []byte, e event) ([]byte, error) {
	switch args := e.Args.(type) {
	case nil, regionArgs, wakeArgs, threadNameArgs:
	case *regionArgs:
		if args == nil {
			return appendStandardEvent(dst, e)
		}
	case *sourceArgs:
		if args == nil {
			return appendStandardEvent(dst, e)
		}
	default:
		return appendStandardEvent(dst, e)
	}
	dst = append(dst, `{"ph":`...)
	dst = appendJSONString(dst, e.Phase)
	dst = append(dst, `,"pid":`...)
	dst = strconv.AppendInt(dst, int64(e.PID), 10)
	dst = append(dst, `,"tid":`...)
	dst = strconv.AppendInt(dst, int64(e.G), 10)
	if !e.Time.IsZero() {
		dst = append(dst, `,"ts":`...)
		dst = append(dst, e.Time.text[:e.Time.n]...)
	}
	if e.Name != "" {
		dst = append(dst, `,"name":`...)
		dst = appendJSONString(dst, e.Name)
	}
	if e.Category != "" {
		dst = append(dst, `,"cat":`...)
		dst = appendJSONString(dst, e.Category)
	}
	if e.Scope != "" {
		dst = append(dst, `,"s":`...)
		dst = appendJSONString(dst, e.Scope)
	}
	switch args := e.Args.(type) {
	case regionArgs:
		dst = appendTaskArgs(dst, args.TaskID)
	case *regionArgs:
		dst = appendTaskArgs(dst, args.TaskID)
	case wakeArgs:
		dst = append(dst, `,"args":{"waker_id":`...)
		dst = strconv.AppendInt(dst, int64(args.WakerID), 10)
		dst = append(dst, '}')
	case *sourceArgs:
		dst = append(dst, `,"args":{"ev_profiler_source_file":`...)
		dst = appendJSONString(dst, args.File)
		dst = append(dst, `,"ev_profiler_source_line":`...)
		dst = strconv.AppendUint(dst, uint64(args.Line), 10)
		dst = append(dst, '}')
	case threadNameArgs:
		dst = append(dst, `,"args":{"name":`...)
		dst = appendJSONString(dst, args.Name)
		dst = append(dst, '}')
	}
	return append(dst, '}'), nil
}

func appendTaskArgs(dst []byte, task trace.TaskID) []byte {
	dst = append(dst, `,"args":{"task_id":`...)
	dst = strconv.AppendUint(dst, uint64(task), 10)
	return append(dst, '}')
}

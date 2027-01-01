package main

import (
	"encoding/json"
	"strconv"
)

// These strings can be copied verbatim into a JSON string. Let the standard
// encoder handle everything else (Unicode, controls, HTML and escaped text).
func plainJSON(s string) bool {
	for i := range len(s) {
		b := s[i]
		if b < 0x20 || b >= 0x7f || b == '"' || b == '\\' || b == '<' || b == '>' || b == '&' {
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

// Only the decimal representation produced by timestamp is copied as a
// number. Other forms must obey the standard JSON encoder's validation.
func plainTimestamp(s json.Number) bool {
	if s == "" {
		return true
	}
	dot := len(s) - 4
	if dot < 1 || s[dot] != '.' || (dot > 1 && s[0] == '0') {
		return false
	}
	for i := range len(s) {
		if i != dot && (s[i] < '0' || s[i] > '9') {
			return false
		}
	}
	return true
}

func appendStandardEvent(dst []byte, e event) ([]byte, error) {
	data, err := json.Marshal(e)
	if err != nil {
		return nil, err
	}
	// The converter supplies empty scratch; keep Marshal's result directly
	// so an escaped large event isn't copied a second time before budget validation.
	if len(dst) == 0 {
		return data, nil
	}
	return append(dst, data...), nil
}

// The hot path has a fixed shape. Field order, omission rules and signed
// integer types match the event's JSON tags; no general-purpose escaping
// or arbitrary number serialization is implemented here.
func appendEvent(dst []byte, e event) ([]byte, error) {
	if !plainJSON(e.Phase) || !plainJSON(e.Name) || !plainJSON(e.Category) || !plainTimestamp(e.Time) {
		return appendStandardEvent(dst, e)
	}
	switch args := e.Args.(type) {
	case nil, regionArgs, wakeArgs:
	case *sourceArgs:
		if args == nil || !plainJSON(args.File) {
			return appendStandardEvent(dst, e)
		}
	case threadNameArgs:
		if !plainJSON(args.Name) {
			return appendStandardEvent(dst, e)
		}
	default:
		return appendStandardEvent(dst, e)
	}
	dst = append(dst, `{"ph":`...)
	dst = appendPlainJSON(dst, e.Phase)
	dst = append(dst, `,"pid":`...)
	dst = strconv.AppendInt(dst, int64(e.PID), 10)
	dst = append(dst, `,"tid":`...)
	dst = strconv.AppendInt(dst, int64(e.G), 10)
	if e.Time != "" {
		dst = append(dst, `,"ts":`...)
		dst = append(dst, e.Time...)
	}
	if e.Name != "" {
		dst = append(dst, `,"name":`...)
		dst = appendPlainJSON(dst, e.Name)
	}
	if e.Category != "" {
		dst = append(dst, `,"cat":`...)
		dst = appendPlainJSON(dst, e.Category)
	}
	switch args := e.Args.(type) {
	case regionArgs:
		dst = append(dst, `,"args":{"task_id":`...)
		dst = strconv.AppendUint(dst, uint64(args.TaskID), 10)
		dst = append(dst, '}')
	case wakeArgs:
		dst = append(dst, `,"args":{"waker_id":`...)
		dst = strconv.AppendInt(dst, int64(args.WakerID), 10)
		dst = append(dst, '}')
	case *sourceArgs:
		dst = append(dst, `,"args":{"ev_profiler_source_file":`...)
		dst = appendPlainJSON(dst, args.File)
		dst = append(dst, `,"ev_profiler_source_line":`...)
		dst = strconv.AppendUint(dst, uint64(args.Line), 10)
		dst = append(dst, '}')
	case threadNameArgs:
		dst = append(dst, `,"args":{"name":`...)
		dst = appendPlainJSON(dst, args.Name)
		dst = append(dst, '}')
	}
	return append(dst, '}'), nil
}

package main

import (
	"encoding/json"
	"strconv"

	"golang.org/x/exp/trace"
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
	if !plainJSON(e.Phase) || !plainJSON(e.Name) || !plainJSON(e.Category) || !plainJSON(e.Scope) {
		return appendStandardEvent(dst, e)
	}
	switch args := e.Args.(type) {
	case nil, regionArgs, wakeArgs:
	case *regionArgs:
		if args == nil {
			return appendStandardEvent(dst, e)
		}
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
	if !e.Time.IsZero() {
		dst = append(dst, `,"ts":`...)
		dst = append(dst, e.Time.text[:e.Time.n]...)
	}
	if e.Name != "" {
		dst = append(dst, `,"name":`...)
		dst = appendPlainJSON(dst, e.Name)
	}
	if e.Category != "" {
		dst = append(dst, `,"cat":`...)
		dst = appendPlainJSON(dst, e.Category)
	}
	if e.Scope != "" {
		dst = append(dst, `,"s":`...)
		dst = appendPlainJSON(dst, e.Scope)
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

func appendTaskArgs(dst []byte, task trace.TaskID) []byte {
	dst = append(dst, `,"args":{"task_id":`...)
	dst = strconv.AppendUint(dst, uint64(task), 10)
	return append(dst, '}')
}

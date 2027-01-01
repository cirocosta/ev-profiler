package main

import (
	"bytes"
	"strings"
	"testing"

	"golang.org/x/exp/trace"
)

func TestPairCheckRequiresExplicitDistinctSelectedEndpoints(t *testing.T) {
	for _, tc := range []struct {
		start, end string
		ok         bool
	}{
		{"", "", true},
		{"phase=sent", "", false},
		{"", "phase=reply", false},
		{"phase=sent", "phase=sent", false},
		{"phase=sent", "phase=other", false},
		{"phase=sent", "phase=reply", true},
	} {
		o := options{logPoints: selectedLogs(t, "phase=sent", "phase=reply")}
		err := o.setPairCheck(tc.start, tc.end)
		if (err == nil) != tc.ok {
			t.Fatalf("%+v: %v", tc, err)
		}
		if tc.start == "" && tc.end == "" && o.pairCheck != nil {
			t.Fatal("default pair checker enabled")
		}
	}
	var name string
	if setEndpoint(&name, "") == nil || name != "" {
		t.Fatal("empty endpoint accepted")
	}
	if err := setEndpoint(&name, "phase=sent"); err != nil {
		t.Fatal(err)
	}
	if setEndpoint(&name, "phase=other") == nil || name != "phase=sent" {
		t.Fatal("repeated endpoint accepted")
	}
}

func TestPairCheckClassifiesObservedEndpointsAndReportsDeterministically(t *testing.T) {
	p := pairTracker{spec: pairSpec{"phase=sent", "phase=reply"}, tasks: make(map[trace.TaskID]pairState)}
	for _, x := range []struct {
		id   trace.TaskID
		name string
		time trace.Time
	}{
		{1, "phase=sent", 10}, {1, "phase=reply", 11},
		{2, "phase=sent", 12}, {3, "phase=reply", 13},
		{4, "phase=sent", 14}, {4, "phase=sent", 15}, {4, "phase=reply", 16},
		{5, "phase=reply", 17}, {5, "phase=sent", 18},
		{6, "phase=sent", 20}, {6, "phase=reply", 19},
		{7, "phase=reply", 21}, {7, "phase=reply", 22},
		{8, "phase=sent", 23}, {8, "phase=reply", 23},
		{trace.BackgroundTask, "phase=sent", 24}, {trace.NoTask, "phase=reply", 25},
		{9, "phase=other", 26}, {22, "phase=sent", 27},
		{10, "phase=reply", 28}, {10, "phase=sent", 28},
		{11, "phase=reply", 29}, {11, "phase=sent", 30}, {11, "phase=reply", 31},
	} {
		if err := p.observe(x.name, x.id, x.time); err != nil {
			t.Fatal(err)
		}
	}
	want := "go-trace: log pair check (complete=2, start-only=2, end-only=1, duplicate=3, reversed=3, unattributed points=2)\n" +
		"go-trace: log pair start-only example task=2\n" +
		"go-trace: log pair end-only example task=3\n" +
		"go-trace: log pair duplicate example task=4\n" +
		"go-trace: log pair reversed example task=5\n"
	for range 20 {
		var out bytes.Buffer
		p.report(&out)
		if out.String() != want {
			t.Fatalf("got %q want %q", out.String(), want)
		}
	}
}

func TestPairCheckBoundsTasksBeforeNewEntry(t *testing.T) {
	p := pairTracker{spec: pairSpec{"phase=sent", "phase=reply"}, tasks: make(map[trace.TaskID]pairState)}
	for i := range maxPairTasks {
		p.tasks[trace.TaskID(i+1)] = pairState{first: 1, flags: sawStart}
	}
	if err := p.observe("phase=sent", trace.TaskID(maxPairTasks+1), 2); err == nil || len(p.tasks) != maxPairTasks {
		t.Fatal("pair budget exceeded")
	}
	if err := p.observe("phase=reply", 1, 2); err != nil || p.tasks[1].flags != sawStart|sawEnd {
		t.Fatal("existing task should complete", err)
	}
}

func TestPairCheckOnRecordedTasksDoesNotChangeJSON(t *testing.T) {
	raw := captureLogPoints(t)
	o := options{logPoints: selectedLogs(t, "phase=sent", "phase=reply")}
	var baseline, output, diag bytes.Buffer
	if err := convert(bytes.NewReader(raw), &baseline, &diag, o); err != nil {
		t.Fatal(err)
	}
	if strings.Contains(diag.String(), "log pair") {
		t.Fatal("default emitted pair diagnostics")
	}
	if err := o.setPairCheck("phase=sent", "phase=reply"); err != nil {
		t.Fatal(err)
	}
	diag.Reset()
	if err := convert(bytes.NewReader(raw), &output, &diag, o); err != nil {
		t.Fatal(err)
	}
	if !bytes.Equal(baseline.Bytes(), output.Bytes()) {
		t.Fatal("pair check changed original event bytes")
	}
	if !strings.Contains(diag.String(), "complete=2, start-only=0, end-only=0, duplicate=0, reversed=0, unattributed points=0") {
		t.Fatal(diag.String())
	}
}

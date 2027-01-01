package main

import (
	"bytes"
	"context"
	"fmt"
	runtimeTrace "runtime/trace"
	"strconv"
	"strings"
	"testing"
	"time"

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

func TestFlightRecorderLogPairsAreSnapshotLocal(t *testing.T) {
	var first, second bytes.Buffer
	func() {
		fr := runtimeTrace.NewFlightRecorder(runtimeTrace.FlightRecorderConfig{MinAge: time.Minute, MaxBytes: 4 << 20})
		if err := fr.Start(); err != nil {
			t.Fatal(err)
		}
		defer fr.Stop()
		ctx, task := runtimeTrace.NewTask(context.Background(), "flight-request")
		runtimeTrace.Log(ctx, "phase", "sent")
		_, err := fr.WriteTo(&first)
		if err != nil {
			task.End()
			t.Fatal(err)
		}
		done := make(chan struct{})
		go func() {
			runtimeTrace.Log(ctx, "phase", "reply")
			close(done)
		}()
		<-done
		task.End()
		if _, err := fr.WriteTo(&second); err != nil {
			t.Fatal(err)
		}
	}()

	o := options{logPoints: selectedLogs(t, "phase=sent", "phase=reply")}
	if err := o.setPairCheck("phase=sent", "phase=reply"); err != nil {
		t.Fatal(err)
	}
	var a, b []logJSON
	var outputs [2][]byte
	for i, raw := range []*bytes.Buffer{&first, &second} {
		var out, diag bytes.Buffer
		if err := convert(bytes.NewReader(raw.Bytes()), &out, &diag, o); err != nil {
			t.Fatal(err)
		}
		want := []string{
			"complete=0, start-only=1, end-only=0, duplicate=0, reversed=0, unattributed points=0",
			"complete=1, start-only=0, end-only=0, duplicate=0, reversed=0, unattributed points=0",
		}[i]
		if !strings.Contains(diag.String(), want) {
			t.Fatalf("snapshot %d: %s", i, &diag)
		}
		var marks []logJSON
		for _, e := range logJSONEvents(t, out.Bytes()) {
			if e.Ph == "i" {
				marks = append(marks, e)
			}
		}
		if i == 0 {
			a = marks
		} else {
			b = marks
		}
		outputs[i] = out.Bytes()
	}
	if len(a) != 1 || len(b) != 2 || a[0].Name != "phase=sent" || b[1].Name != "phase=reply" ||
		a[0] != b[0] || b[0].Args.Task != b[1].Args.Task || b[0].Tid == b[1].Tid ||
		b[0].Args.Task == trace.BackgroundTask || b[0].Args.Task == trace.NoTask {
		t.Fatalf("unexpected overlap/identity: first=%+v second=%+v", a, b)
	}
	t.Run("each import keeps only this snapshot", func(t *testing.T) {
		id := strconv.FormatUint(uint64(a[0].Args.Task), 10)
		for i, raw := range outputs {
			var result struct {
				Recording struct {
					Origin string `json:"origin_ns"`
					Tracks []struct {
						Number int
						Tid    trace.GoID
					}
				}
				Marks struct {
					Total  int
					GoTask string `json:"go_task"`
					Rows   []struct {
						Name     string
						Track    int
						At       uint64 `json:"at_ns"`
						GoTaskID string `json:"go_task_id"`
					}
				}
			}
			query(t, raw, &result, "marks", "--go-task", id)
			if result.Marks.Total != i+1 || len(result.Marks.Rows) != i+1 || result.Marks.GoTask != id {
				t.Fatalf("snapshot %d: %+v", i, result.Marks)
			}
			origin, err := strconv.ParseUint(result.Recording.Origin, 10, 64)
			if err != nil {
				t.Fatal(err)
			}
			for j, row := range result.Marks.Rows {
				absolute := origin + row.At
				timestamp := fmt.Sprintf("%d.%03d", absolute/1000, absolute%1000)
				var tid trace.GoID
				for _, tr := range result.Recording.Tracks {
					if tr.Number == row.Track {
						tid = tr.Tid
					}
				}
				if row.GoTaskID != id || row.Name != b[j].Name || timestamp != b[j].Ts.String() || tid != b[j].Tid {
					t.Fatalf("snapshot %d row %d: %+v timestamp=%s tid=%d", i, j, row, timestamp, tid)
				}
			}
		}
	})
}

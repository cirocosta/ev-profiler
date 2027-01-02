// Owned task fixture: nested task, cross-goroutine end, partial boundaries.
package main

import (
	"context"
	"os"
	"runtime/trace"
)

func main() {
	_, pre := trace.NewTask(context.Background(), "before capture")
	if err := trace.Start(os.Stdout); err != nil {
		panic(err)
	}
	ctx, parent := trace.NewTask(context.Background(), "request")
	childCtx, child := trace.NewTask(ctx, "parse")
	done := make(chan struct{})
	trace.Log(ctx, "phase", "sent")
	go func() {
		defer close(done)
		trace.WithRegion(childCtx, "parse", func() { trace.Log(childCtx, "phase", "processed") })
		child.End()
		trace.Log(ctx, "phase", "reply")
		parent.End()
	}()
	<-done
	pre.End() // Native reader has no matching begin in this recording.
	_, incomplete := trace.NewTask(context.Background(), "after capture")
	trace.Stop()
	incomplete.End()
}

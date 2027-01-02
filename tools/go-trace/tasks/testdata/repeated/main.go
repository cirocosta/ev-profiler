package main

import (
	"context"
	"os"
	"runtime/trace"
)

func main() {
	if err := trace.Start(os.Stdout); err != nil {
		panic(err)
	}
	_, task := trace.NewTask(context.Background(), "<parse>\né")
	task.End()
	task.End()
	_, empty := trace.NewTask(context.Background(), "")
	empty.End()
	trace.Stop()
}

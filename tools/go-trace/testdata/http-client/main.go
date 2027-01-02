// Generates four request-local task traces using only an owned HTTP/1
// loopback server. The error path injects a failure before DialContext
// opens a socket. Gates establish ordering; timeouts only bound failures.
package main

import (
	"context"
	"errors"
	"fmt"
	"io"
	"net"
	"net/http"
	"net/http/httptest"
	"net/http/httptrace"
	"os"
	"runtime/trace"
	"time"
)

func mark(ctx context.Context, phase string) { trace.Log(ctx, "http-phase", phase) }

func withHooks(ctx context.Context) context.Context {
	return httptrace.WithClientTrace(ctx, &httptrace.ClientTrace{
		GetConn: func(string) { mark(ctx, "get-conn") },
		GotConn: func(httptrace.GotConnInfo) { mark(ctx, "got-conn") },
		WroteRequest: func(info httptrace.WroteRequestInfo) {
			if info.Err != nil {
				mark(ctx, "write-error")
			} else {
				mark(ctx, "write-ok")
			}
		},
		GotFirstResponseByte: func() { mark(ctx, "first-byte") },
	})
}

func await(ctx context.Context, ready <-chan struct{}) {
	select {
	case <-ready:
	case <-ctx.Done():
		panic(ctx.Err())
	}
}

func success(parent context.Context) {
	ctx, task := trace.NewTask(parent, "successful")
	defer task.End()
	// Only this deliberately in-process server can share the client task
	// context. This is not distributed tracing over HTTP.
	got, releaseHeaders := make(chan struct{}), make(chan struct{})
	headers, releaseBody := make(chan struct{}), make(chan struct{})
	result := make(chan error, 1)
	server := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		mark(ctx, "server-received")
		close(got)
		select {
		case <-releaseHeaders:
		case <-r.Context().Done():
			return
		}
		w.Header().Set("Content-Length", "2")
		w.WriteHeader(http.StatusOK)
		w.(http.Flusher).Flush()
		select {
		case <-releaseBody:
		case <-r.Context().Done():
			return
		}
		_, _ = io.WriteString(w, "ok")
	}))
	defer server.Close()
	transport := &http.Transport{}
	defer transport.CloseIdleConnections()
	// A fresh transport with no configured proxy, redirects, or retries in
	// this fixture (fixed successful response, no preexisting connection).
	client := &http.Client{Transport: transport}
	mark(ctx, "admitted")
	go func() {
		result <- consume(ctx, client, server.URL, headers)
	}()
	await(ctx, got)
	mark(ctx, "release-headers")
	close(releaseHeaders)
	await(ctx, headers)
	mark(ctx, "release-body")
	close(releaseBody)
	select {
	case err := <-result:
		if err != nil {
			panic(err)
		}
	case <-ctx.Done():
		panic(ctx.Err())
	}
}

func consume(ctx context.Context, client *http.Client, url string, headers chan<- struct{}) error {
	req, err := http.NewRequestWithContext(withHooks(ctx), http.MethodGet, url, nil)
	if err != nil {
		return err
	}
	resp, err := client.Do(req)
	if err != nil {
		return err
	}
	mark(ctx, "headers")
	close(headers)
	bytes, err := io.ReadAll(resp.Body)
	closeErr := resp.Body.Close()
	if err != nil {
		return err
	}
	if closeErr != nil {
		return closeErr
	}
	if string(bytes) != "ok" || resp.StatusCode != http.StatusOK {
		return fmt.Errorf("unexpected response status %d, body %q", resp.StatusCode, bytes)
	}
	mark(ctx, "body-done")
	return nil
}

func preWriteFailure(parent context.Context) {
	ctx, task := trace.NewTask(parent, "pre-write-failure")
	defer task.End()
	injected := errors.New("injected local dial failure")
	transport := &http.Transport{
		DialContext: func(context.Context, string, string) (net.Conn, error) {
			return nil, injected
		},
	}
	defer transport.CloseIdleConnections()
	client := &http.Client{Transport: transport}
	// DialContext never actually opens a connection; the URL is loopback.
	req, err := http.NewRequestWithContext(withHooks(ctx), http.MethodGet, "http://127.0.0.1:1/", nil)
	if err != nil {
		panic(err)
	}
	mark(ctx, "admitted")
	resp, err := client.Do(req)
	if resp != nil {
		resp.Body.Close()
	}
	if !errors.Is(err, injected) {
		panic(fmt.Errorf("want injected failure, got %v", err))
	}
	mark(ctx, "request-error")
}

// A small HTTP/1 request can fit in net/http's write buffer. Fail the
// underlying in-memory connection write unconditionally, without sending
// even one byte. This tests whether WroteRequest is evidence of peer receipt.
type failingWriteConn struct {
	net.Conn
	ctx context.Context
	err error
}

func (c failingWriteConn) Write([]byte) (int, error) {
	mark(c.ctx, "underlying-write-error")
	return 0, c.err
}

func bufferedWriteFailure(parent context.Context) {
	ctx, task := trace.NewTask(parent, "buffered-write-failure")
	defer task.End()
	injected := errors.New("injected local connection write failure")
	local, peer := net.Pipe()
	defer local.Close()
	defer peer.Close()
	transport := &http.Transport{
		DialContext: func(context.Context, string, string) (net.Conn, error) {
			return failingWriteConn{Conn: local, ctx: ctx, err: injected}, nil
		},
	}
	defer transport.CloseIdleConnections()
	client := &http.Client{Transport: transport}
	req, err := http.NewRequestWithContext(withHooks(ctx), http.MethodGet, "http://127.0.0.1:1/", nil)
	if err != nil {
		panic(err)
	}
	mark(ctx, "admitted")
	resp, err := client.Do(req)
	if resp != nil {
		resp.Body.Close()
	}
	if !errors.Is(err, injected) {
		panic(fmt.Errorf("want injected write failure, got %v", err))
	}
	mark(ctx, "request-error")
}

func main() {
	if len(os.Args) != 2 {
		panic("usage: fixture OUTPUT.trace")
	}
	f, err := os.Create(os.Args[1])
	if err != nil {
		panic(err)
	}
	if err = trace.Start(f); err != nil {
		f.Close()
		panic(err)
	}
	ctx, cancel := context.WithTimeout(context.Background(), 10*time.Second)
	defer cancel()
	success(ctx)
	preWriteFailure(ctx)
	bufferedWriteFailure(ctx)
	reject, task := trace.NewTask(ctx, "local-guard")
	// This explicitly models a guard refusal, with no HTTP call.
	mark(reject, "guard-reject")
	task.End()
	trace.Stop()
	if err = f.Close(); err != nil {
		panic(err)
	}
}

# Where did an HTTP request spend its time?

A local admission timer, a request write callback and an actual HTTP
response describe different milestones. Use recorded Go task IDs to retain
their identity even when callbacks execute on different goroutines.

This is an **owned synthetic fixture**, not a latency benchmark or a real
service measurement. It adds no importer or runtime code.

## Four outcomes

The [generator](main.go) uses one fresh HTTP/1 loopback server, one injected
dial failure, one in-memory connection that fails all writes with zero
bytes accepted, and one local guard refusal. No external hosts, DNS
lookups, credentials or exchange services are involved. Channel gates
separate response headers from the body; their ordering is the control,
not their wall-clock duration. The deadline only bounds fixture failure.

```mermaid
sequenceDiagram
    participant A as Application
    participant C as HTTP client
    participant W as Write goroutine
    participant S as Owned server
    A->>C: admitted (task ID)
    C->>C: get-conn / got-conn
    C->>W: Write request
    W->>W: write-ok callback
    alt underlying connection write fails
        W-->>C: zero bytes, injected error
        C-->>A: request-error
    else loopback success
        W->>S: request bytes
        S->>S: server-received
        A->>S: release-headers
        S-->>C: response headers / first-byte
        C-->>A: headers (Do returned)
        A->>S: release-body
        S-->>C: body
        C-->>A: body-done (read and close succeeded)
    end
```

The diagram distinguishes the fixture's paths; it is not a generic
guarantee of callback order. The shared server-side task context in this
in-process test is intentional. A real HTTP request does not automatically
carry a Go trace task ID across a network or another process.

## Reproduce

From the repository root, using a built EV Profiler CLI on PATH, Python 3
and Go 1.27.1 or a compatible reader for the saved
[`http.trace`](http.trace):

```sh
fixture=tools/go-trace/testdata/http-client
capture="$fixture/http.trace"
flags=
for phase in admitted guard-reject get-conn got-conn write-ok write-error \
  first-byte headers body-done request-error server-received \
  release-headers release-body underlying-write-error
do
  flags="$flags -log-point http-phase=$phase"
done
go -C tools/go-trace run . -blocks $flags \
  -check-log-pair-start http-phase=admitted \
  -check-log-pair-end http-phase=write-ok \
  < "$capture" > http.json 2> http.diagnostics
ev-profiler marks http.json --go-task 3 --limit 0
python3 "$fixture/verify.py" "$capture" http.json --pair-diagnostics http.diagnostics
```

The flags contain only fixed phase names, with no user-controlled
arguments. To regenerate on Go 1.26 or later using its matching native
reader:

```sh
go build -trimpath -o http-fixture "$fixture/main.go"
./http-fixture fresh.trace
```

Set `capture=fresh.trace` and repeat the first sequence, using task IDs
from that recording. The verifier compares the complete sets of
phase name, task ID, emitting goroutine and absolute integer nanosecond
timestamp from `go tool trace -d=parsed` and EV Profiler, both for all marks
and for each separate task selection. It also checks phase membership
and the controlled ordering, and checks the pair diagnostic when supplied.
It does not infer missing endpoints or assume
that independent task IDs identify the same operation.

## The counterexample

On the saved Go 1.27.1 Linux/amd64 capture, the verifier reported:

```text
successful task=1 marks=10
  admitted           G=1    +0ns
  get-conn           G=12   +72128ns
  got-conn           G=12   +207680ns
  write-ok           G=15   +243136ns
  server-received    G=18   +310720ns
  release-headers    G=1    +317632ns
  first-byte         G=14   +387712ns
  headers            G=12   +422912ns
  release-body       G=1    +428160ns
  body-done          G=12   +462784ns
pre-write-failure task=2 marks=3
  admitted           G=1    +0ns
  get-conn           G=1    +11584ns
  request-error      G=1    +25664ns
buffered-write-failure task=3 marks=6
  admitted           G=1    +0ns
  get-conn           G=1    +1472ns
  got-conn           G=1    +12352ns
  write-ok           G=36   +34304ns
  underlying-write-error G=36   +34752ns
  request-error      G=1    +49216ns
local-guard task=4 marks=1
  guard-reject       G=1    +0ns
exact native and EV agreement: 20 marks; 4 tasks
```

The displayed offsets are relative to the earliest phase **of each
task**, not the recording origin. The verifier translates the EV
recording-relative timestamps using its exact recorded origin before
comparing with the native reader. The saved trace's SHA-256 is
`ba9f4403af1148f82f102db7ba3fd2ee2ec30d11b50f807f77bf36cd8799564c`.

The third task records a successful `WroteRequest` callback **448 ns
before** the failing underlying write. In this controlled fixture the
connection accepts zero bytes, so neither the hook's nil error nor the
elapsed time to it establishes that the peer received the request.
On Go 1.27.1, [Request.write](https://github.com/golang/go/blob/go1.27.1/src/net/http/request.go)
defers the callback; [the HTTP/1 write loop](https://github.com/golang/go/blob/go1.27.1/src/net/http/transport.go)
then separately flushes the buffered writer.

The converter's one-pair diagnostic consequently reports:
```text
complete=2, start-only=1, end-only=0, duplicate=0, reversed=0, unattributed points=0
```

Two complete admission/write pairs do **not** mean two successful requests.
Only task 1 consumed a response. Task 2 is start-only; task 4 is outside
the diagnostic because it emitted neither selected endpoint. These are
recorded observations, not a proof that a different incomplete capture
had no writes.

Twenty new captures each on Go 1.26.4 and Go 1.27.1 gave exact native/EV
agreement for all 800 recorded phase points. Do not compare the durations
as performance measurements: there are no fixed timing thresholds.

## Interpret the phases

| Phase | What it can support | What it does not establish |
| --- | --- | --- |
| Admitted | The application reached its chosen HTTP boundary | Any bytes sent |
| GotConn | Transport acquired a connection | New connection vs reused (unless separately recorded) |
| WroteRequest | Observed local write result | Flush success, on-wire time, peer receipt |
| First response byte | First byte of response headers available | Final response completion or body read |
| Do returned | Response headers parsed on success | Complete body or successful application processing |
| Body done | This fixture successfully read the body and closed it | Peer processing beyond the observed response |

The [Go ClientTrace contract](https://pkg.go.dev/net/http/httptrace#ClientTrace)
allows concurrent callbacks on different goroutines, callbacks after a
request fails or completes, and repeated WroteRequest events on retries.
A first response byte can precede final headers, for example with interim
responses. For production diagnostics, choose application-specific
boundaries, retain only non-sensitive phase labels and explicitly represent
errors and repeated, incomplete or unordered observations. Do not infer
network RTT, time on a remote server or delivery success by subtracting
independent aggregate histogram percentiles. A valid ordered callback
pair describes only the elapsed interval between those observed points.

For application queueing, resource waiting, scheduler delays and CPU
observations, see the [two-request incident](../incident/README.md).

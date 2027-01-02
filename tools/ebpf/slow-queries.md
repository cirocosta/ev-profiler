# Why some queries are slow

A query of PostgreSQL that takes 0.2 ms most of the time takes 3 ms now and
then. A CPU profile of the server does not say why, as the query is not on
a CPU then. This asks [evp-wall](README.md#record-wall-time) and compares
the slow ones with the others. The same works for any function of any
program that handles a request.

It records every process that has a part in it, so read
[where not to do that](README.md#a-request-through-several-processes)
first. This was a database of its own in a virtual machine with 4 CPUs,
PostgreSQL 18 from the packages of Ubuntu, and `pgbench` at scale 1.

## Record

Only the client is named. `--follow` finds the server, and `--span` records
each call of `PortalRun`, in which PostgreSQL runs a query:

```
$ PG=/usr/lib/postgresql/18/bin
$ sudo --preserve-env=PGPASSWORD evp-wall -o pg.json --follow \
    --span query=$PG/postgres:PortalRun \
    -- $PG/pgbench -h 127.0.0.1 -U lab -c 8 -j 2 -t 400 bench
...
evp-wall: 14 threads, 191592 stretches, 995 CPU samples, 22405 spans. Read them with: ev-profiler summary pg.json
evp-wall: it followed waits into postgres (166311), postgres (166318), postgres (166316)
```

Each connection has a server process. `ev-profiler summary pg.json --limit 0`
lists the tracks, and 28 is the `causes` track of one of them.

## Compare the slow ones with the others

```
$ ev-profiler diff pg.json pg.json --track 28 --during query \
    --slowest 20 --before-longer 0 --each \
    --skip '[kernel' --skip libc --skip function:0x
...
Mean weight of one occurrence: 163.19 us before (of 2800), 3.14 ms after (of 20), +2.98 ms.

Change in own cost for one occurrence, by weight (6 of 17 changed; 42 unchanged)
    before      after      change    share  function
  63.44 us    1.17 ms    +1.11 ms  -1.55pp  [on cpu]
  57.88 us    1.10 ms    +1.04 ms  -0.40pp  XLogFlush  postgres
  31.76 us  651.13 us  +619.37 us  +1.28pp  WaitEventSetWait  postgres
```

`--before-longer 0` is every query, and `--each` compares one with one. A
slow query takes 2.98 ms more. 1.04 ms of that is `XLogFlush`, which waits
until the log is on the disk. With `--cost total`, where a function has the
cost of what it calls and waits for too, one row stands out:

```
     before      after      change     share  function
  151.61 us    3.07 ms    +2.91 ms   +4.76pp  XactLockTableWait  postgres
```

So the query does not wait for the disk itself. It waits for a transaction
that has changed the same row, and that one waits for the disk.

## See who waits for whom

```
$ ev-profiler tree pg.json --track 28 --during query --slowest 20 \
    --focus XactLockTableWait --skip '[kernel' --skip lib ...
     total   total%       own  function
  61.32 ms  100.00%         -  (all)
  58.58 ms   95.54%         -    [blocked]
  58.58 ms   95.54%         -    > [woken by postgres]
  43.16 ms   70.38%         -      [blocked]
  35.06 ms   57.18%         -        [woken by postgres]
  18.91 ms   30.84%         -          [blocked]
  10.50 ms   17.13%  10.50 ms            XLogFlush  postgres
   5.01 ms    8.17%         -            [woken by postgres]
   ...
   9.23 ms   15.06%   9.23 ms          [on cpu]
   ...
   5.57 ms    9.09%   5.57 ms        XLogFlush  postgres
```

It is a queue. The one that the query waits for waits for another for more
than half of the time, and some of those wait for a third. Each keeps the
lock while it writes the log. (The functions between are left out here with
more `--skip function:`.)

Nothing in this knows of locks or of PostgreSQL. It is who woke whom, and
what that one did before.

## Test it

If this is right, the slow queries go away when a commit does not wait for
the disk. `synchronous_commit=off` does that for one connection. It can lose
the last transactions when the machine fails, so it is a test here and not
advice. Three runs each in turns, 24,000 transactions in a run, without the
recorder:

| `synchronous_commit` | median | 99% | 99.9% | transactions each second |
| --- | --- | --- | --- | --- |
| `on` | 1.34 ms | 6.12 ms | 9.34 ms | 3,600 to 5,700 |
| `off` | 0.70 ms | 2.40 ms | 3.40 ms | 8,500 to 10,400 |

At scale 1 all transactions change the same row of `pgbench_branches`, so
there is always a queue. What makes it long is the time that each holds the
lock.

# Profile EV Profiler with itself

The shipped fixtures are small, so a command that reads one ends before a
sampling recorder sees it. `generate.py` writes one large recording per
supported format. All of them come from one fixed call tree, so runs write
the same bytes and the formats can be compared with each other. Names,
paths and addresses are invented.

```sh
cargo build --locked --release
EVP=./target/release/ev-profiler
dsymutil $EVP # macOS: source lines and inlined calls
python3 tools/self-profile/generate.py /tmp/evp-large
$EVP record /tmp/evp-self -- $EVP top /tmp/evp-large/pprof.pb
$EVP top /tmp/evp-self
$EVP top /tmp/evp-self --by line
```

Name formats to write only those, `--samples N` to change the size, and
`--gzip` to also write a compressed copy. The default set takes about 430
MiB, and twice the formats at once (`--jobs`) need about twice the memory.

`check.py` writes small recordings of the same tree and compares what each
command answers with a count made in Python. It covers `top`, `tree`,
`stacks`, `callers`, `folded`, `diff`, stack filters, `--range`, gzip and the
shares in text. It prints every difference and exits 1 if there is one:

```sh
python3 tools/self-profile/check.py $EVP
```

Record one program at a time. Instruments captures that overlap can come
back without samples.

To compare two builds, count instructions as well as time. On macOS
`/usr/bin/time -l` reports the instructions retired, which vary far less
between runs than the wall clock.

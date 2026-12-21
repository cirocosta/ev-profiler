# A Linux perf recording

`workload.perf.gz` holds all 24 samples of one run in an x86-64
Ubuntu 24.04 VM with perf 6.8.12. I built the workload with rustc
1.99.1 on the host. Each frame makes seven million trips around one
loop and three million around the other. For a comparison, change
7000000 to 3000000 in a second run.

```
rustc -O -g -C force-frame-pointers=yes -C symbol-mangling-version=v0 --edition 2024 workload.rs
perf record -e cpu-clock:u -F 29 -g -o perf.data -- ./workload 60 7000000
perf script --ns --no-inline --no-demangle -i perf.data -F comm,pid,tid,time,event,ip,sym,dso > workload.perf
```

I replaced the workload path with `/bin/workload` and the pid and tid
with 10001, stripped trailing whitespace and compressed the text with
`gzip -n -9`. The recording has no CPU field.

The perf recorder counted 24 samples. Independently count the first
frame after each header in the export, before demangling any name.

```
gzip -dc workload.perf.gz | awk '/cpu-clock:u:$/ { getline; print $2 }' | sort | uniq -c
```

The symbols ending in `6layout` and `5paint` have 16 and 8 samples
respectively. Repeating the measurement will give different counts.

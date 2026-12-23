import pathlib, subprocess, sys, statistics, csv, json, math, time
d=pathlib.Path(sys.argv[1])
prefix=sys.argv[2]
rounds=int(sys.argv[3])
out=[]
for mode in ["constant","leaf","all","mixed","real-replay"]:
    # three AB/BA pairs (12 processes per workload, six per variant)
    for pair in range(3):
        for variant in ["base","candidate","candidate","base"]:
            bin=d/variant/"target/release/examples/bench_prefix"
            args=([*prefix.split()] if prefix else [])+[str(bin),str(d/(mode+".perf")),str(rounds)]
            p=subprocess.run(args,check=True,capture_output=True,text=True)
            nums=[int(x) for x in p.stdout.splitlines()]
            assert len(nums)==rounds
            out.extend((mode,pair,variant,i,n) for i,n in enumerate(nums))
    print(mode,flush=True)
with (d/"timings.csv").open("w") as f:
    w=csv.writer(f);w.writerow(["mode","pair","variant","sample","ns"]);w.writerows(out)
def pct(vals,p): return sorted(vals)[max(0,math.ceil(len(vals)*p)-1)]/1e6
for mode in ["constant","leaf","all","mixed","real-replay"]:
    for variant in ["base","candidate"]:
        vals=[r[-1] for r in out if r[0]==mode and r[2]==variant]
        print(mode,variant,len(vals),*(round(pct(vals,p),3) for p in [.5,.95,.99]))

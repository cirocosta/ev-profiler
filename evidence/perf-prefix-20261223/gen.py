import gzip, pathlib, re, sys
d=pathlib.Path(sys.argv[1])
for mode in ("constant","leaf","all","mixed"):
    n=8192
    with (d/(mode+".perf")).open("w") as f:
        for i in range(n):
            f.write(f"worker 7/7 [000] 1.{i:09d}: cpu-clock:u:\n")
            for depth in range(32):
                pc=0x7f000000+depth*64
                if mode=="all" or (mode=="leaf" and depth==0) or (mode=="mixed" and depth%7==0):
                    pc+=i%3
                # mixed varies unresolved leaf, inherited source, and caller image.
                symbol=f"crate::frame_{depth}"
                image="/bin/app"
                if mode=="mixed":
                    if depth==0 and i%4==0: symbol="[unknown]"
                    if depth==31 and i%5==0: image="/bin/other"
                f.write(f"  {pc:016x} {symbol}+0x{pc%64:x} ({image})\n")
                if mode=="mixed" and depth==1: f.write(f"  /src/file.rs:{7+i%2}\n")
            f.write("\n")
# The 24 genuine, sanitized stack sample records are replayed with monotonic
# timestamps 512 times; this is a replay workload, not 12k new samples.
raw=gzip.decompress((d/"base/crates/import/tests/fixtures/perf/workload.perf.gz").read_bytes()).decode()
rows=[x for x in raw.strip().split("\n\n") if x]
(d/"real.perf").write_text(raw)
with (d/"real-replay.perf").open("w") as f:
    for i in range(512):
        for j,row in enumerate(rows):
            f.write(re.sub(r'^([^\n]*?)\d+\.\d+:', lambda m:m[1]+f"1.{i*len(rows)+j:09d}:",row,count=1)+"\n\n")

# A V8 CPU profile

`workload.cpuprofile` is what Node 24 wrote for `workload.js`:

```
node --cpu-prof --cpu-prof-interval 500 workload.js
```

One thing was changed by hand: the directory of the script in its
`url` is written `file:///work/`.

`workload.own.txt` is the number of samples per leaf function as
`own.py` counts them with the JSON parser of the Python standard
library. The test compares the decoder with it. V8 inlined most of the
workload's small functions, so the call tree is not the one the source
suggests: that is what a real profile looks like.

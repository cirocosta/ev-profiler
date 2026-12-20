// a workload that says what it does: user timing marks and measures,
// synchronous file reads, and garbage to collect.
const fs = require("node:fs");
const { performance } = require("node:perf_hooks");

function spin(ms) {
  const until = performance.now() + ms;
  let x = 0;
  while (performance.now() < until) x += Math.sqrt(x + 1);
  return x;
}

for (let frame = 1; frame <= 20; frame++) {
  performance.mark(`frame ${frame}`);
  const start = performance.now();
  spin(1);
  fs.readFileSync(__filename);
  const junk = [];
  for (let i = 0; i < 20000; i++) junk.push({ i, text: "x".repeat(8) });
  spin(frame % 5 === 0 ? 6 : 1);
  performance.measure("frame", { start, end: performance.now() });
}

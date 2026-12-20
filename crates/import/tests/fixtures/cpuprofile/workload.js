// A workload for a V8 CPU profile fixture: a call tree that is known,
// with recursion, busy for about half a second.
function mix(x) {
  for (let i = 0; i < 20000; i++) {
    x ^= x << 13;
    x ^= x >>> 7;
    x ^= x << 17;
  }
  return x;
}

function readInput(seed) {
  return mix(seed) + 1;
}

function parse(seed) {
  let total = 0;
  for (let i = 0; i < 3; i++) total += readInput(seed + i);
  return total + mix(seed);
}

function descend(seed, depth) {
  if (depth === 0) return mix(seed);
  return descend(seed + 1, depth - 1) + depth;
}

function draw(seed) {
  return mix(mix(seed)) + 2;
}

function render(seed) {
  return draw(seed) + descend(seed, 6);
}

let sink = 0;
const until = Date.now() + 500;
while (Date.now() < until) {
  sink += parse(sink + 3);
  sink += render(sink + 7);
}
console.log(sink | 0);

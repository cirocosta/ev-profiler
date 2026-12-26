#![allow(dead_code)]
mod chronology;
use chronology::{Key, Request, Viewport};
use evp_model::{Builder, Kind, SymbolRef, TrackSpec, Unit};
use std::{
    alloc::{GlobalAlloc, Layout, System},
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering::Relaxed},
    },
    time::{Duration, Instant},
};
struct Count;
static ALLOCS: AtomicUsize = AtomicUsize::new(0);
static BYTES: AtomicUsize = AtomicUsize::new(0);
fn count(n: usize) {
    ALLOCS.fetch_add(1, Relaxed);
    BYTES.fetch_add(n, Relaxed);
}
unsafe impl GlobalAlloc for Count {
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        count(l.size());
        unsafe { System.alloc(l) }
    }
    unsafe fn realloc(&self, p: *mut u8, l: Layout, n: usize) -> *mut u8 {
        count(n);
        unsafe { System.realloc(p, l, n) }
    }
    unsafe fn alloc_zeroed(&self, l: Layout) -> *mut u8 {
        count(l.size());
        unsafe { System.alloc_zeroed(l) }
    }
    unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
        unsafe { System.dealloc(p, l) }
    }
}
#[global_allocator]
static A: Count = Count;
fn main() {
    let n = 2_000_000;
    let depth = 16;
    let mut b = Builder::new("chronology-worker-probe");
    b.clock(0);
    let track = b
        .track(TrackSpec::new("explicit", Kind::Intervals, Unit::Time))
        .unwrap();
    let symbols: Vec<_> = (0..16)
        .map(|i| b.symbol(SymbolRef::new(&format!("frame-{i}"))).unwrap())
        .collect();
    let width = 2 * depth as u64 + 100;
    let stride = width + 100;
    for i in 0..n {
        let group = (i / depth) as u64;
        let nested = (i % depth) as u64;
        let start = group * stride + nested / 2;
        let end = group * stride + width - nested / 2;
        b.span(track, start..end, symbols[i % symbols.len()], None)
            .unwrap();
    }
    let p = Arc::new(b.finish().unwrap());
    let span = p.duration() / 2;
    let max_start = p.duration() - span;
    let caller = std::thread::current();
    let mut work = chronology::start(p, Arc::new(move || caller.unpark())).unwrap();
    let mut run = |i: usize| {
        let start = ((i as u128 * 7_919_173) % u128::from(max_start + 1)) as u64;
        let key = Key {
            revision: (i + 1) as u64,
            viewport: Viewport {
                track,
                clock: start..start + span,
                rows: 0..16,
                columns: 3840,
            },
        };
        let t = Instant::now();
        work.ask(Request::View(key.clone()));
        while work.update().is_none() {
            std::thread::park_timeout(Duration::from_millis(20));
        }
        assert_eq!(work.current().key.as_ref(), Some(&key));
        assert_eq!(work.current().grid.width, 1024);
        std::hint::black_box(&work.current().grid.cells);
        t.elapsed().as_nanos()
    };
    let cold = run(0);
    for i in 1..201 {
        run(i);
    }
    let times = std::env::args().nth(1).unwrap().parse::<usize>().unwrap();
    let mut ns = Vec::with_capacity(times);
    ALLOCS.store(0, Relaxed);
    BYTES.store(0, Relaxed);
    let t = Instant::now();
    for i in 201..201 + times {
        ns.push(run(i));
    }
    let elapsed = t.elapsed().as_nanos();
    let a = ALLOCS.load(Relaxed);
    let bytes = BYTES.load(Relaxed);
    ns.sort_unstable();
    println!(
        "production Latest worker 2m spans depth16 width1024 cells16384, cold_ns={cold} warm_count={times} warm_total_ns={elapsed} p50={} p95={} p99={} allocations={a} requested_bytes={bytes}",
        ns[times / 2],
        ns[times * 95 / 100],
        ns[times * 99 / 100]
    );
}

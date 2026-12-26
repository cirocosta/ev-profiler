use std::time::{Duration,Instant};
#[inline(never)]
fn owned_cpu_burn(mut state:u64)->u64 {
    for i in 0..100_000u64 {
        state=state.rotate_left(13).wrapping_mul(0x9e3779b97f4a7c15).wrapping_add(i);
        std::hint::black_box(state);
    }
    state
}
fn main(){
    println!("OWNED_PY_CHILD pid={}",std::process::id());
    let end=Instant::now()+Duration::from_secs(20);
    let mut state=1;
    while Instant::now()<end { state=owned_cpu_burn(state); }
    std::hint::black_box(state);
}

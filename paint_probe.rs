use std::{alloc::{GlobalAlloc, Layout, System},cell::Cell,time::Instant};
thread_local! { static ACTIVE:Cell<bool>=const{Cell::new(false)}; static COUNT:Cell<usize>=const{Cell::new(0)};static BYTES:Cell<usize>=const{Cell::new(0)}; }
struct Measured;
fn count(n:usize){if ACTIVE.try_with(Cell::get).unwrap_or(false){let _=COUNT.try_with(|c|c.set(c.get()+1));let _=BYTES.try_with(|c|c.set(c.get()+n));}}
unsafe impl GlobalAlloc for Measured{unsafe fn alloc(&self,l:Layout)->*mut u8{count(l.size());unsafe{System.alloc(l)}}unsafe fn alloc_zeroed(&self,l:Layout)->*mut u8{count(l.size());unsafe{System.alloc_zeroed(l)}}unsafe fn realloc(&self,p:*mut u8,l:Layout,n:usize)->*mut u8{count(n);unsafe{System.realloc(p,l,n)}}unsafe fn dealloc(&self,p:*mut u8,l:Layout){unsafe{System.dealloc(p,l)}}}
#[global_allocator]static ALLOC:Measured=Measured;
pub struct Mark{at:Instant,count:usize,bytes:usize}
impl Mark{fn now()->Self{Self{at:Instant::now(),count:COUNT.with(Cell::get),bytes:BYTES.with(Cell::get)}}fn delta(self)->(u128,usize,usize){(self.at.elapsed().as_nanos(),COUNT.with(Cell::get)-self.count,BYTES.with(Cell::get)-self.bytes)}}
pub struct Probe{kind:&'static str,start:Option<Mark>,lane:Option<(u128,usize,usize)>}
impl Probe{pub fn start(kind:&'static str)->Self{COUNT.with(|c|c.set(0));BYTES.with(|c|c.set(0));ACTIVE.with(|a|a.set(true));Self{kind,start:Some(Mark::now()),lane:None}}pub fn mark(&self)->Mark{Mark::now()}pub fn lane(&mut self,mark:Mark){self.lane=Some(mark.delta());}}
impl Drop for Probe{fn drop(&mut self){let (ns,a,b)=self.start.take().unwrap().delta();ACTIVE.with(|c|c.set(false));let (ln,la,lb)=self.lane.unwrap_or_default();eprintln!("PROBE,{},{ns},{a},{b},{ln},{la},{lb}",self.kind);}}
pub fn stamp()->u128{static ZERO:std::sync::OnceLock<Instant>=std::sync::OnceLock::new();ZERO.get_or_init(Instant::now).elapsed().as_nanos()}

    use std::alloc::{GlobalAlloc,Layout,System};
    use std::cell::Cell as CountCell;
    thread_local! {
        static MEASURE: CountCell<bool> = const { CountCell::new(false) };
        static ALLOCS: CountCell<usize> = const { CountCell::new(0) };
        static BYTES: CountCell<usize> = const { CountCell::new(0) };
    }
    struct Measuring;
    fn measured(n:usize) {
        if MEASURE.try_with(CountCell::get).unwrap_or(false) {
            let _=ALLOCS.try_with(|c|c.set(c.get()+1));
            let _=BYTES.try_with(|c|c.set(c.get()+n));
        }
    }
    unsafe impl GlobalAlloc for Measuring {
        unsafe fn alloc(&self,l:Layout)->*mut u8 {measured(l.size());unsafe{System.alloc(l)}}
        unsafe fn alloc_zeroed(&self,l:Layout)->*mut u8{measured(l.size());unsafe{System.alloc_zeroed(l)}}
        unsafe fn realloc(&self,p:*mut u8,l:Layout,n:usize)->*mut u8{measured(n);unsafe{System.realloc(p,l,n)}}
        unsafe fn dealloc(&self,p:*mut u8,l:Layout){unsafe{System.dealloc(p,l)}}
    }
    #[global_allocator] static PROBE_ALLOC:Measuring=Measuring;

    #[test]
    #[ignore="private matched selected-row CPU and allocation proof"]
    fn selected_row_bench() {
        use evp_model::{Builder,Kind,Unit,TrackSpec,SymbolRef};
        let env=|key:&str,default| std::env::var(key).ok().and_then(|v|v.parse::<usize>().ok()).unwrap_or(default);
        let frames=env("EVP_INSPECT_FRAMES",16666);
        let draws_count=env("EVP_INSPECT_DRAWS",frames);
        let steps=env("EVP_INSPECT_STEPS",2000000);
        let mut b=Builder::new("draw selection synthetic");
        b.clock(0);b.clock((draws_count as u64)*1000);
        let track=b.track(TrackSpec::new("UI",Kind::Intervals,Unit::Time).thread(Some(1),Some(1))).unwrap();
        let symbols:Vec<_>=["frame","build","layout","hash","paint","render"].into_iter().map(|name|b.symbol(SymbolRef::new(name)).unwrap()).collect();
        for i in 0..frames {
            let t=i as u64*1000;
            for (j,(a,z)) in [(10,900),(10,20),(20,30),(30,40),(40,50),(100,900)].into_iter().enumerate() {
                b.span(track,t+a..t+z,symbols[j],Option::None).unwrap();
            }
        }
        let draws=(0..draws_count).map(|i|{let t=(i as i64)*1000;Draw{dispatch:t,target:t+800,interval:1000,serial:Some(i as u64+1),presented:Some(t+2000),render_end:Some(t+900),skipped:false,repeats:Option::None,dropped:false,next:Option::None}}).collect();
        b.presentation(draws,Some((1,1))).unwrap();
        let profile=Arc::new(b.finish().unwrap());
        let mut lane=Lane::new(Projection::new(profile.draws()).unwrap(),profile.clone(),track);
        let choose=|i:usize,lane:&mut Lane| {
            let row=i.wrapping_mul(8191)%frames;
            let r=lane.select(Action::Select(row,row..row+1),&profile,track).unwrap();
            assert_eq!(r.range,Some(row as u64*1000..row as u64*1000+900));
            std::hint::black_box(&lane.detail);
        };
        for i in 0..256{choose(i,&mut lane);}
        let mut ns=Vec::with_capacity(steps);
        ALLOCS.with(|c|c.set(0));BYTES.with(|c|c.set(0));MEASURE.with(|c|c.set(true));
        let start=std::time::Instant::now();
        for i in 0..steps {let t=std::time::Instant::now();choose(i,&mut lane);ns.push(t.elapsed().as_nanos());}
        let total=start.elapsed().as_nanos();MEASURE.with(|c|c.set(false));
        ns.sort_unstable();println!("selection frames={} rows={} spans={} steps={} p50={} p95={} p99={} total={} alloc={} bytes={}",frames,draws_count,profile.track(track).spans().len(),steps,ns[steps/2],ns[steps*95/100],ns[steps*99/100],total,ALLOCS.with(CountCell::get),BYTES.with(CountCell::get));
    }

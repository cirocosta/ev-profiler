    #[test]
    #[ignore = "private combined chronology CPU probe"]
    fn same_clock_bench() {
        use evp_model::{Draw, Builder, Kind, TrackSpec, Unit, SymbolRef};
        let draws_count=std::env::var("EVP_ALIGN_DRAWS").ok().map(|s|s.parse::<usize>().unwrap()).unwrap_or(100_000);
        let steps=std::env::var("EVP_ALIGN_STEPS").ok().map(|s|s.parse::<usize>().unwrap()).unwrap_or(2200);
        let zoom=std::env::var("EVP_ALIGN_ZOOM").ok().map(|s|s.parse::<usize>().unwrap()).unwrap_or(1);
        let depth=16; let groups=6250; let span_width=2*depth as u64+100;let stride=span_width+100;
        let mut b=Builder::new("combined synthetic");b.clock(0);
        let track=b.track(TrackSpec::new("explicit spans",Kind::Intervals,Unit::Time).thread(Some(1),Some(1))).unwrap();
        let symbols:Vec<_>=(0..16).map(|i|b.symbol(SymbolRef::new(&format!("frame-{i}"))).unwrap()).collect();
        for g in 0..groups {for d in 0..depth {let start=g as u64*stride+(d/2) as u64;let end=g as u64*stride+span_width-(d/2) as u64;b.span(track,start..end,symbols[d],None).unwrap();}}
        let duration=(groups-1) as u64*stride+span_width;
        let draws=(0..draws_count).map(|i| {let at=(i as u128*u128::from(duration)/draws_count as u128) as i64;Draw{dispatch:at,target:at+10,interval:10,serial:Some(i as u64+1),presented:(i%5!=3).then_some(at+10+if i%7==0{10}else{0}),render_end:Some(at+5),skipped:false,repeats:None,dropped:i%5==3,next:None}}).collect();
        b.presentation(draws,Some((1,1))).unwrap();let p=Arc::new(b.finish().unwrap());let mut rig=script_viewer(p.clone(),track);let window=rig.windows()[0];settle(&mut rig,window,false);
        button(&mut rig,window,"Chronology");settle(&mut rig,window,true);
        for _ in 0..zoom{button(&mut rig,window,"Zoom +");settle(&mut rig,window,true);}
        let (at,_) = point_of(&rig, |cell| matches!(cell, Cell::Mixed{..}));
        let run=|_i:usize,rig:&mut Rig|{let revision=rig.handler().app().chronology.as_ref().unwrap().wanted.as_ref().unwrap().revision;let t=std::time::Instant::now();click(rig,window,at);assert!(rig.frame_now(window));let view=rig.handler().app().chronology.as_ref().unwrap();assert_eq!(view.wanted.as_ref().unwrap().revision,revision);assert!(view.selected.is_none());t.elapsed().as_nanos()};
        for i in 0..64{run(i,&mut rig);}let mut ns=Vec::with_capacity(steps);let start=std::time::Instant::now();for i in 0..steps {ns.push(run(i,&mut rig));}let elapsed=start.elapsed().as_nanos();ns.sort_unstable();let grid=&rig.handler().app().chronology.as_ref().unwrap().work.current().grid;println!("same-clock draws={draws_count} spans=100000 zoom={zoom} steps={steps} width={} rows={} p50={} p95={} p99={} total={elapsed}",grid.width,grid.rows.len(),ns[steps/2],ns[steps*95/100],ns[steps*99/100]);
    }

use evp_import::{decode_as, Format, Limits};
use std::{env, fs, hint::black_box, time::Instant};
fn main() {
    let mut args = env::args().skip(1);
    let input = fs::read(args.next().unwrap()).unwrap();
    let rounds = args.next().unwrap().parse::<usize>().unwrap();
    if rounds == 0 {
        println!("{:?}", decode_as(Format::PerfScript, &input, Limits::default()).unwrap());
        return;
    }
    let profile = decode_as(Format::PerfScript, black_box(&input), Limits::default()).unwrap();
    eprintln!("{} bytes, {} symbols, {} paths, {} samples", input.len(), profile.symbols().len(), profile.path_count(), profile.tracks().iter().map(|t| t.samples().len()).sum::<usize>());
    drop(profile);
    for _ in 0..rounds {
        let started = Instant::now();
        let profile = decode_as(Format::PerfScript, black_box(&input), Limits::default()).unwrap();
        println!("{}", started.elapsed().as_nanos());
        black_box(&profile);
        drop(profile);
    }
}

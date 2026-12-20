// two different costs for the same pair of functions.
use std::hint::black_box;

#[inline(never)]
fn layout(mut width: u64, n: usize) -> u64 {
    for _ in 0..n {
        width = black_box(width.rotate_left(9).wrapping_add(5));
    }
    width
}

#[inline(never)]
fn paint(mut pixel: u64, n: usize) -> u64 {
    for _ in 0..n {
        pixel = black_box(pixel.rotate_right(5) ^ 42);
    }
    pixel
}

fn main() {
    let mut args = std::env::args().skip(1);
    let frames = args.next().unwrap().parse::<usize>().unwrap();
    let split = args.next().unwrap().parse::<usize>().unwrap();
    let mut value = 1;
    for _ in 0..frames {
        value = layout(value, split);
        value = paint(value, 10_000_000 - split);
    }
    println!("{value}");
}

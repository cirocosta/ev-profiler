use evp_import::{Options, decode, read_from};
use std::io::Write;
#[test]
fn gzip_named_perf_stream_matches_slice() {
    let text = b"app 1 1.0: cpu:\n 1 main (app)\n\n";
    let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
    encoder.write_all(text).unwrap();
    let mut gzip = encoder.finish().unwrap();
    gzip.push(b'\n'); // permitted gzip padding
    let options = Options::default();
    let expected = decode("sample.perf.gz", &gzip, &options).unwrap();
    let got = read_from("sample.perf.gz", &gzip[..], &options).unwrap();
    assert_eq!(format!("{expected:?}"), format!("{got:?}"));
}
#[test]
fn final_inline_sample_without_newline_uses_perf_limit() {
    let text = b"app 1 1.0: cpu: 1 main (app)";
    let options = Options {
        max_bytes: 12,
        max_perf_bytes: 100,
        ..Options::default()
    };
    for name in ["sample.perf", "capture"] {
        assert!(read_from(name, &text[..], &options).is_ok(), "{name}");
    }
}

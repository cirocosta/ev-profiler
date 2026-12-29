use evp_import::{ImportError, Options, decode, read_from};
use std::io::{Read, Write};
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

/// More than one block of 8 MiB, each of which ends inside a sample.
#[test]
fn a_long_perf_text_reads_as_it_does_whole() {
    let mut text = String::from("\u{feff}# comment\n");
    let pad = "é".repeat(2000);
    for n in 0..4500 {
        let thread = n % 7;
        let sample = format!(
            "app 1/{thread} [000] 1.{n:09}: cpu:\n\t1 leaf{n} (app)\n\t2 {pad} (app)\n\t3 main (app)\n\n"
        );
        text.push_str(&sample);
    }
    assert!(text.len() > 2 * (8 << 20), "{}", text.len());
    let options = Options::default();
    let read = |bytes: &[u8]| {
        let whole = decode("", bytes, &options).map(|p| format!("{p:?}"));
        let blocks = read_from("", bytes, &options).map(|p| format!("{p:?}"));
        (
            whole.map_err(|e| e.to_string()),
            blocks.map_err(|e| e.to_string()),
        )
    };
    let (whole, blocks) = read(text.as_bytes());
    assert!(whole.is_ok() && whole == blocks);
    // a flaw far into it is at the same line.
    let (whole, blocks) = read((text.clone() + "not a sample\n").as_bytes());
    assert!(whole.unwrap_err().contains("on line 22502"));
    assert!(blocks.unwrap_err().contains("on line 22502"));
    // and text that is none is refused, though its start was read.
    let (whole, blocks) = read(&[text.as_bytes(), b"\xff\n"].concat());
    assert!(whole.is_err());
    assert!(blocks.unwrap_err().contains("perf-script is a text format"));
}

#[test]
fn uncompressed_pprof_content_precedes_a_perf_extension() {
    let compressed = include_bytes!("fixtures/pprof/cpu.pprof");
    let mut bytes = Vec::new();
    flate2::read::GzDecoder::new(&compressed[..])
        .read_to_end(&mut bytes)
        .unwrap();
    let options = Options::default();
    for name in ["capture.perf", "capture.perf-script", "capture.pprof"] {
        let whole = decode(name, &bytes, &options).unwrap();
        let stream = read_from(name, &bytes[..], &options).unwrap();
        assert_eq!(format!("{whole:?}"), format!("{stream:?}"));
        let limit = bytes.len() as u64 - 1;
        let bounded = Options {
            max_bytes: limit,
            ..options
        };
        assert!(matches!(
            read_from(name, &bytes[..], &bounded),
            Err(ImportError::TooLarge { limit: got }) if got == limit
        ));
    }
}

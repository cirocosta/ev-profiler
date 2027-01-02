//! Compiles the kernel side with clang. The object is part of the binary.

use std::{env, path::PathBuf, process::Command};

fn main() {
    println!("cargo:rerun-if-changed=src/wall.bpf.c");
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap()).join("wall.bpf.o");
    let arch = match env::var("CARGO_CFG_TARGET_ARCH").unwrap().as_str() {
        "aarch64" => "arm64",
        "x86_64" => "x86",
        other => panic!("no eBPF register layout for {other}"),
    };
    // the directory where debian and ubuntu keep asm/types.h.
    let multiarch = format!(
        "/usr/include/{}-linux-gnu",
        env::var("CARGO_CFG_TARGET_ARCH").unwrap()
    );
    let status = Command::new("clang")
        .args(["-g", "-O2", "-Wall", "-Werror", "-target", "bpf"])
        .arg(format!("-D__TARGET_ARCH_{arch}"))
        .arg(format!("-I{multiarch}"))
        .args(["-c", "src/wall.bpf.c", "-o"])
        .arg(&out)
        .status()
        .expect("clang is needed to compile src/wall.bpf.c");
    assert!(status.success(), "clang could not compile src/wall.bpf.c");
}

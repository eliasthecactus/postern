//! On macOS the keys live in the Secure Enclave, and Apple offers the way to them in Swift only.

use std::{env, path::PathBuf, process::Command};

fn output(program: &str, args: &[&str]) -> String {
    let out = Command::new(program).args(args).output().unwrap_or_else(|e| panic!("{program}: {e}"));
    assert!(out.status.success(), "{program} {args:?}: {}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8(out.stdout).expect("a path").trim().to_owned()
}

fn main() {
    println!("cargo::rerun-if-changed=src/enclave.swift");
    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("macos") {
        return;
    }
    let out = PathBuf::from(env::var_os("OUT_DIR").expect("cargo sets it"));
    let arch = match env::var("CARGO_CFG_TARGET_ARCH").as_deref() {
        Ok("aarch64") => "arm64",
        _ => "x86_64",
    };
    let sdk = output("xcrun", &["--sdk", "macosx", "--show-sdk-path"]);
    let library = out.join("libpostern_enclave.a");
    output(
        "xcrun",
        &[
            "swiftc",
            "-parse-as-library",
            "-O",
            "-emit-library",
            "-static",
            "-module-name",
            "PosternEnclave",
            "-target",
            &format!("{arch}-apple-macosx11.0"),
            "-sdk",
            &sdk,
            "-o",
            library.to_str().expect("a plain path"),
            "src/enclave.swift",
        ],
    );
    println!("cargo::rustc-link-search=native={}", out.display());
    println!("cargo::rustc-link-lib=static=postern_enclave");
    // The Swift runtime is a part of macOS. The compiler's own folder has small pieces for older systems.
    println!("cargo::rustc-link-search=native={sdk}/usr/lib/swift");
    let compiler = PathBuf::from(output("xcrun", &["--find", "swiftc"]));
    if let Some(usr) = compiler.parent().and_then(|bin| bin.parent()) {
        println!("cargo::rustc-link-search=native={}", usr.join("lib/swift/macosx").display());
    }
    for framework in ["CryptoKit", "Foundation", "LocalAuthentication", "Security"] {
        println!("cargo::rustc-link-lib=framework={framework}");
    }
}

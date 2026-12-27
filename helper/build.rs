use std::{env, path::Path, process::Command};

fn main() {
    for f in ["helper.rc", "helper.manifest", "../assets/clip.ico"] {
        println!("cargo:rerun-if-changed={f}");
    }
    let out = env::var("OUT_DIR").unwrap();
    let obj = Path::new(&out).join("default-manifest.o");
    let ok = Command::new("windres")
        .args(["helper.rc", "-O", "coff", "-o"])
        .arg(&obj)
        .status()
        .expect("windres not found: add MinGW-w64's bin folder to PATH");
    assert!(ok.success(), "windres failed");
    // MinGW's gcc links its own default-manifest.o, which would clash with ours. With -B it
    // finds this file first and links it instead.
    println!("cargo:rustc-link-arg-bins=-B{out}/");
}

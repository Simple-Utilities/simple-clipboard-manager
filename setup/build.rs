use std::{env, fs, path::Path, process::Command};

fn main() {
    let out = env::var("OUT_DIR").unwrap();
    for f in ["setup.rc", "setup.manifest", "../assets/clip.ico"] {
        println!("cargo:rerun-if-changed={f}");
    }
    for exe in ["simple-clipboard-manager.exe", "simple-clipboard-manager-helper.exe"] {
        let built = format!("../target/release/{exe}");
        println!("cargo:rerun-if-changed={built}");
        let payload = Path::new(&out).join(exe);
        if Path::new(&built).exists() {
            fs::copy(built, &payload).unwrap();
        } else if env::var("PROFILE").unwrap() == "release" {
            panic!("build the app and helper first: use build.cmd");
        } else {
            // Lets tests and clippy run before the programs have been built.
            fs::write(&payload, []).unwrap();
        }
    }
    let ok = Command::new("windres")
        .args(["setup.rc", "-O", "coff", "-o"])
        .arg(Path::new(&out).join("default-manifest.o"))
        .status()
        .expect("windres not found: add MinGW-w64's bin folder to PATH");
    assert!(ok.success(), "windres failed");
    // MinGW's gcc links its own default-manifest.o, which would clash with ours. With -B it
    // finds this file first and links it instead.
    println!("cargo:rustc-link-arg-bins=-B{out}/");
}

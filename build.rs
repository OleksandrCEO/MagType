//! Links libtinyasr from MAGTYPE_TINYASR_DIR (the Nix devShell sets it; README.md explains how to build one by hand).

use std::env;

fn main() {
    println!("cargo:rerun-if-env-changed=MAGTYPE_TINYASR_DIR");
    let dir = env::var("MAGTYPE_TINYASR_DIR").expect("MAGTYPE_TINYASR_DIR is not set, see TinyASR in README.md");
    println!("cargo:rustc-link-search=native={dir}");
    println!("cargo:rustc-link-lib=dylib=tinyasr");
    if env::var("CARGO_CFG_UNIX").is_ok() {
        println!("cargo:rustc-link-arg=-Wl,-rpath,{dir}");
    }
}

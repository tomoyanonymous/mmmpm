//! Passes the target triple to the program, which selects native plugins by it.

fn main() {
    let target = std::env::var("TARGET").expect("cargo sets TARGET for build scripts");
    println!("cargo:rustc-env=MMMPM_TARGET={target}");
    println!("cargo:rerun-if-changed=build.rs");
}

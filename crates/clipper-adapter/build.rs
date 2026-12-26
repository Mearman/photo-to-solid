//! Builds the vendored release of `Clipper2` with its own C interface. In WebAssembly the browser loads a module of the same release instead.

use std::path::PathBuf;
use std::{env, io};

fn main() -> io::Result<()> {
    if env::var("CARGO_CFG_TARGET_FAMILY").is_ok_and(|family| family.contains("wasm")) {
        return Ok(());
    }
    let own = env::var_os("CARGO_MANIFEST_DIR")
        .ok_or_else(|| io::Error::other("Cargo sets no folder"))?;
    let own = PathBuf::from(own);
    let vendor = own.join("../../vendor/clipper2").canonicalize()?;
    println!("cargo::rerun-if-changed={}", vendor.display());
    println!("cargo::rerun-if-changed=shim");
    let sources = ["engine", "offset", "rectclip", "triangulation"];
    let mut build = cc::Build::new();
    let android = env::var("CARGO_CFG_TARGET_OS").is_ok_and(|system| system == "android");
    if android {
        // No Android device has a C++ library for applications, so it goes into the program.
        build.cpp_link_stdlib("c++_static");
    }
    build
        .cpp(true)
        .std("c++17")
        .warnings(false)
        .files(sources.map(|part| vendor.join(format!("src/clipper.{part}.cpp"))))
        .file(own.join("shim/clipper.cpp"))
        .include(vendor.join("include"))
        .flag_if_supported("-ffp-contract=off")
        .flag_if_supported("/fp:precise")
        .opt_level(2)
        .try_compile("clipper2")
        .map_err(io::Error::other)?;
    if android {
        // The other half of that library, which the first half calls.
        println!("cargo::rustc-link-lib=c++abi");
    }
    Ok(())
}

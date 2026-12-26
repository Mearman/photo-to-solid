//! Builds the vendored release of `manifold` with its own C interface. In WebAssembly the browser loads the release's own module instead.

use std::path::{Path, PathBuf};
use std::{env, fs, io};

/// The number that the release's `CMakeLists.txt` sets.
fn set(cmake: &str, name: &str) -> io::Result<String> {
    let line = cmake
        .lines()
        .find_map(|line| line.strip_prefix(&format!("set({name} ")));
    let value = line.and_then(|line| line.strip_suffix(')'));
    let value = value.ok_or_else(|| io::Error::other(format!("CMakeLists.txt sets no {name}")))?;
    Ok(value.trim_matches('"').to_owned())
}

/// Writes the header that CMake would make.
fn version_header(vendor: &Path, out: &Path) -> io::Result<()> {
    let cmake = fs::read_to_string(vendor.join("CMakeLists.txt"))?;
    let mut header = fs::read_to_string(vendor.join("version.h.in"))?;
    let mut parts = Vec::new();
    for part in ["MAJOR", "MINOR", "PATCH"] {
        let name = format!("MANIFOLD_VERSION_{part}");
        let value = set(&cmake, &name)?;
        header = header.replace(&format!("@{name}@"), &value);
        parts.push(value);
    }
    let suffix = set(&cmake, "MANIFOLD_VERSION_SUFFIX")?;
    let header = header
        .replace("@MANIFOLD_VERSION_SUFFIX@", &suffix)
        .replace("@MANIFOLD_VERSION@", &parts.join("."));
    fs::create_dir_all(out.join("manifold"))?;
    fs::write(out.join("manifold/version.h"), header)
}

fn main() -> io::Result<()> {
    if env::var("CARGO_CFG_TARGET_FAMILY").is_ok_and(|family| family.contains("wasm")) {
        return Ok(());
    }
    let variable = |name| env::var_os(name).ok_or_else(|| io::Error::other("Cargo sets no folder"));
    let vendor = PathBuf::from(variable("CARGO_MANIFEST_DIR")?).join("../../vendor/manifold");
    let vendor = vendor.canonicalize()?;
    println!("cargo::rerun-if-changed={}", vendor.display());
    let out = PathBuf::from(variable("OUT_DIR")?);
    version_header(&vendor, &out)?;

    let mut sources = Vec::new();
    for folder in ["src", "bindings/c"] {
        for entry in fs::read_dir(vendor.join(folder))? {
            let path = entry?.path();
            if path.extension().is_some_and(|extension| extension == "cpp") {
                sources.push(path);
            }
        }
    }
    sources.sort();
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
        .files(sources)
        .includes(
            ["include", "src", "bindings/c", "bindings/c/include"].map(|path| vendor.join(path)),
        )
        .include(&out)
        .define("MANIFOLD_PAR", "-1")
        // The settings of the release's own build that keep results from depending on the processor.
        .flag_if_supported("-ffp-contract=off")
        .flag_if_supported("-fexcess-precision=standard")
        .flag_if_supported("/fp:precise")
        .flag_if_supported("/bigobj")
        .define("NOMINMAX", None)
        .opt_level(2)
        .try_compile("manifold")
        .map_err(io::Error::other)?;
    if android {
        // The other half of that library, which the first half calls.
        println!("cargo::rustc-link-lib=c++abi");
    }
    Ok(())
}

//! Writes the Swift and C of the bridge into `generated/`, beside the sources that Xcode's compiler reads.

fn main() {
    println!("cargo:rerun-if-changed=src/lib.rs");
    swift_bridge_build::parse_bridges(["src/lib.rs"])
        .write_all_concatenated("generated", env!("CARGO_PKG_NAME"));
}

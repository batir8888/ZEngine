//! Minimal build script anchoring workspace host/proc-macro feature unification (`cc`, `proc-macro2`, `quote`, `syn`).

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
}

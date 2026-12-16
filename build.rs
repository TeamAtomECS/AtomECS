//! Builds the GPU kernels of AtomECS from `kernels/shaders`, with the `gpu` feature, into `OUT_DIR`. Cargo runs this
//! again whenever the kernels' source changes, so the kernels are always built from the current source. Needs
//! `cargo-gpu`; see `atomecs_build`.
use atomecs_build::{build_kernel_sets, KernelSet};

fn main() {
    if std::env::var_os("CARGO_FEATURE_GPU").is_some() {
        build_kernel_sets("kernels/shaders", &[KernelSet::Plain, KernelSet::Int64]);
    }
}

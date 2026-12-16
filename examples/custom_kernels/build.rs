//! Builds the GPU kernels of the physics in `kernels`, whenever it changes.
fn main() {
    atomecs_build::build_kernels("kernels");
}

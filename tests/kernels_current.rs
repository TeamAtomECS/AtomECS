//! The committed GPU kernels were built from the current source. `build.rs` builds them again whenever a build with
//! the `gpu` feature finds the source changed; this catches a change committed without one.
#[test]
fn committed_kernels_match_their_source() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let committed = std::fs::read_to_string(root.join("src/gpu/kernels.hash")).unwrap();
    assert_eq!(
        committed.trim(),
        atomecs_build::hash_sources(root, atomecs_build::ATOMECS_KERNEL_SOURCES),
        "src/gpu/*.spv are older than their source: build with `--features gpu`, which rebuilds them, and commit them"
    );
}

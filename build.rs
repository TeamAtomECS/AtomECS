//! Gives the GPU backend kernels built from the current source.
//!
//! The kernels are committed (`src/gpu/*.spv`), with a hash of the source they were built from (`src/gpu/kernels.hash`),
//! so that building AtomECS does not need `cargo-gpu`. If the source has changed since, as after editing the physics,
//! the kernels are built again and the committed ones replaced, ready to commit. Old kernels are never used.
use atomecs_build::{
    compile, hash_sources, work_dir, KernelSet, ATOMECS_KERNEL_SOURCES as SOURCES,
};
use std::path::{Path, PathBuf};

fn main() {
    if std::env::var_os("CARGO_FEATURE_GPU").is_none() {
        return;
    }
    let root = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap());
    let out = PathBuf::from(std::env::var("OUT_DIR").unwrap());
    let committed = root.join("src/gpu");
    let hash_file = committed.join("kernels.hash");
    println!("cargo:rerun-if-changed={}", hash_file.display());
    for set in [KernelSet::Plain, KernelSet::Int64] {
        println!(
            "cargo:rerun-if-changed={}",
            committed.join(set.file_name("atomecs")).display()
        );
    }
    // A published crate has no kernel source here, only the kernels.
    let have_sources = SOURCES.iter().all(|s| root.join(s).exists());
    if have_sources {
        for source in SOURCES {
            println!("cargo:rerun-if-changed={}", root.join(source).display());
        }
        let hash = hash_sources(&root, SOURCES);
        let committed_hash = std::fs::read_to_string(&hash_file).unwrap_or_default();
        if committed_hash.trim() != hash {
            rebuild(&root, &out, &committed);
            std::fs::write(&hash_file, format!("{hash}\n")).unwrap();
            println!(
                "cargo:warning=AtomECS's GPU kernels were rebuilt from changed source. Commit src/gpu/*.spv and \
                 src/gpu/kernels.hash with the change."
            );
        }
    }
    for set in [KernelSet::Plain, KernelSet::Int64] {
        let name = set.file_name("atomecs");
        std::fs::copy(committed.join(&name), out.join(&name)).unwrap();
    }
}

/// Builds both sets of kernels from `kernels/shaders`, over the committed ones.
fn rebuild(root: &Path, out: &Path, committed: &Path) {
    let work = work_dir(out);
    for set in [KernelSet::Plain, KernelSet::Int64] {
        let built = compile(&root.join("kernels/shaders"), set, &work);
        std::fs::copy(built, committed.join(set.file_name("atomecs"))).unwrap();
    }
}

//! Compiles GPU kernels for AtomECS from a `build.rs`, so that `cargo build` and `cargo run` always use kernels built
//! from the current source.
//!
//! A function or transition of your own needs GPU kernels of its own. They are made in a crate of kernels: see
//! `examples/custom_kernels` in AtomECS. The app that uses them builds them from its `build.rs`:
//!
//! ```no_run
//! // build.rs
//! fn main() {
//!     atomecs_build::build_kernels("kernels");
//! }
//! ```
//!
//! and gives them to the GPU backend:
//!
//! ```ignore
//! app.add_plugins(GpuPlugin::default().with_kernels(atomecs::include_kernels!("my_kernels")));
//! ```
//!
//! Building kernels needs `cargo-gpu`: `cargo install cargo-gpu --version 0.11.0`. It fetches the compiler that
//! rust-gpu needs, separate from yours; the first build takes minutes. If the kernels cannot be built, the build stops,
//! so that old kernels are never used by mistake.
use std::path::{Path, PathBuf};
use std::process::Command;

/// What AtomECS's own kernels are built from, relative to the `atomecs` package. See [hash_sources].
pub const ATOMECS_KERNEL_SOURCES: &[&str] = &[
    "kernels/src",
    "kernels/Cargo.toml",
    "kernels/shaders/src",
    "kernels/shaders/Cargo.toml",
    "kernels/shaders/Cargo.lock",
    "macros/src",
    "macros/Cargo.toml",
];

/// The version of `cargo-gpu` that AtomECS's kernels are built with.
pub const CARGO_GPU_VERSION: &str = "0.11.0";

/// Which kernels to build from a crate of kernels.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum KernelSet {
    /// For any GPU
    Plain,
    /// For GPUs with 64-bit integers, on which random numbers are faster. Built with the crate's `int64` feature.
    Int64,
}

impl KernelSet {
    /// The name of the file of kernels in this set, made from the crate of kernels named `crate_name`.
    pub fn file_name(self, crate_name: &str) -> String {
        match self {
            KernelSet::Plain => format!("{crate_name}.spv"),
            KernelSet::Int64 => format!("{crate_name}_int64.spv"),
        }
    }
}

/// Builds the crate of kernels in the directory `kernel_crate` (relative to the package whose `build.rs` calls this)
/// into `OUT_DIR`, as `<crate name>.spv`. Tells Cargo to run the build script again whenever the crate, or any local
/// crate it uses, changes. Panics, stopping the build, if the kernels cannot be built.
pub fn build_kernels(kernel_crate: &str) {
    build_kernel_sets(kernel_crate, &[KernelSet::Plain]);
}

/// As [build_kernels], building each of `sets` into `OUT_DIR`.
pub fn build_kernel_sets(kernel_crate: &str, sets: &[KernelSet]) {
    let manifest_dir = PathBuf::from(env("CARGO_MANIFEST_DIR"));
    let kernel_crate = manifest_dir.join(kernel_crate);
    let out_dir = PathBuf::from(env("OUT_DIR"));
    for dir in local_crates(&kernel_crate) {
        println!("cargo:rerun-if-changed={}", dir.join("src").display());
        println!(
            "cargo:rerun-if-changed={}",
            dir.join("Cargo.toml").display()
        );
    }
    println!(
        "cargo:rerun-if-changed={}",
        kernel_crate.join("Cargo.lock").display()
    );
    let name = crate_name(&kernel_crate);
    for set in sets {
        let built = compile(&kernel_crate, *set, &work_dir(&out_dir));
        let file = out_dir.join(set.file_name(&name));
        std::fs::copy(&built, &file).unwrap_or_else(|e| {
            panic!(
                "could not copy kernels from {} to {}: {e}",
                built.display(),
                file.display()
            )
        });
    }
}

/// Compiles one set of kernels from the crate of kernels in `kernel_crate` with `cargo-gpu`, working in `work_dir`, and
/// returns the file of kernels.
pub fn compile(kernel_crate: &Path, set: KernelSet, work_dir: &Path) -> PathBuf {
    // Apart for each crate and set, as two build scripts may build at once. Cargo keeps the shared target directory
    // safe itself.
    let output = work_dir.join(format!(
        "{}-{}",
        fnv(kernel_crate.to_string_lossy().as_bytes()),
        match set {
            KernelSet::Plain => "plain",
            KernelSet::Int64 => "int64",
        }
    ));
    let _ = std::fs::remove_dir_all(&output);
    let mut command = Command::new("cargo-gpu");
    command
        .args(["gpu", "build", "--auto-install-rust-toolchain", "-o"])
        .arg(&output)
        .current_dir(kernel_crate)
        .env("CARGO_TARGET_DIR", work_dir.join("target"));
    if set == KernelSet::Int64 {
        command.args(["--features", "int64", "--capabilities", "Int64"]);
    }
    // Otherwise the inner cargo uses the compiler and flags of the build that runs this.
    for variable in [
        "RUSTC",
        "RUSTDOC",
        "RUSTUP_TOOLCHAIN",
        "RUSTC_WRAPPER",
        "RUSTC_WORKSPACE_WRAPPER",
        "CARGO_ENCODED_RUSTFLAGS",
        "RUSTFLAGS",
        "CARGO",
        "CARGO_MAKEFLAGS",
    ] {
        command.env_remove(variable);
    }
    let result = command.output().unwrap_or_else(|e| {
        panic!(
            "could not run `cargo-gpu` to build the GPU kernels in {}: {e}. Install it with \
             `cargo install cargo-gpu --version {CARGO_GPU_VERSION}`.",
            kernel_crate.display()
        )
    });
    if !result.status.success() {
        panic!(
            "the GPU kernels in {} did not build:\n{}{}",
            kernel_crate.display(),
            String::from_utf8_lossy(&result.stdout),
            String::from_utf8_lossy(&result.stderr)
        );
    }
    let spv: Vec<PathBuf> = std::fs::read_dir(&output)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| path.extension().is_some_and(|e| e == "spv"))
        .collect();
    match spv.as_slice() {
        [file] => file.clone(),
        _ => panic!(
            "expected one file of kernels from {}, found {spv:?}",
            kernel_crate.display()
        ),
    }
}

fn env(name: &str) -> String {
    std::env::var(name)
        .unwrap_or_else(|_| panic!("`{name}` is not set: call this from a build script"))
}

/// Where `cargo-gpu` keeps its work: in the `target` directory of the build that runs this, so that it is kept between
/// builds and shared by profiles.
pub fn work_dir(out_dir: &Path) -> PathBuf {
    // `OUT_DIR` is `<target>/<profile>/build/<package>-<hash>/out`, or one level deeper when cross-compiling.
    let target = out_dir
        .ancestors()
        .find(|dir| dir.file_name().is_some_and(|n| n == "build"))
        .and_then(|build| build.parent())
        .and_then(|profile| profile.parent())
        .unwrap_or(out_dir);
    target.join("atomecs-kernels")
}

/// The name of the package of the crate of kernels.
fn crate_name(kernel_crate: &Path) -> String {
    metadata(kernel_crate)["packages"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| {
            Path::new(p["manifest_path"].as_str().unwrap()) == kernel_crate.join("Cargo.toml")
        })
        .map(|p| p["name"].as_str().unwrap().to_string())
        .expect("the crate of kernels is not in its own metadata")
}

/// The directories of the crate of kernels and of every local crate it depends on, such as AtomECS itself when it is
/// used from a path.
fn local_crates(kernel_crate: &Path) -> Vec<PathBuf> {
    metadata(kernel_crate)["packages"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|p| p["source"].is_null())
        .map(|p| {
            Path::new(p["manifest_path"].as_str().unwrap())
                .parent()
                .unwrap()
                .to_path_buf()
        })
        .collect()
}

fn metadata(kernel_crate: &Path) -> serde_json::Value {
    let mut command = Command::new("cargo");
    command
        .args([
            "metadata",
            "--format-version",
            "1",
            "--offline",
            "--manifest-path",
        ])
        .arg(kernel_crate.join("Cargo.toml"));
    for variable in [
        "RUSTC",
        "RUSTUP_TOOLCHAIN",
        "CARGO_ENCODED_RUSTFLAGS",
        "RUSTFLAGS",
    ] {
        command.env_remove(variable);
    }
    let result = command.output().expect("could not run `cargo metadata`");
    if !result.status.success() {
        panic!(
            "`cargo metadata` failed for the crate of kernels in {}:\n{}",
            kernel_crate.display(),
            String::from_utf8_lossy(&result.stderr)
        );
    }
    serde_json::from_slice(&result.stdout).unwrap()
}

/// A hash of the files in `paths` (files, or directories searched recursively) under `root`: their paths relative to
/// `root`, and their contents with any `\r` removed, so that it is the same on Windows. Used by AtomECS to know whether
/// its committed kernels were built from the current source.
pub fn hash_sources(root: &Path, paths: &[&str]) -> String {
    let mut files = vec![];
    for path in paths {
        collect_files(&root.join(path), &mut files);
    }
    files.sort();
    let mut all = vec![];
    for file in files {
        let relative = file
            .strip_prefix(root)
            .unwrap()
            .to_string_lossy()
            .replace('\\', "/");
        all.extend_from_slice(relative.as_bytes());
        all.push(0);
        all.extend(
            std::fs::read(&file)
                .unwrap()
                .into_iter()
                .filter(|b| *b != b'\r'),
        );
        all.push(0);
    }
    fnv(&all)
}

/// FNV-1a, 64 bits, in hexadecimal: stable across Rust versions, unlike the standard library's hasher.
fn fnv(bytes: &[u8]) -> String {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in bytes {
        hash ^= *byte as u64;
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    format!("{hash:016x}")
}

fn collect_files(path: &Path, files: &mut Vec<PathBuf>) {
    if path.is_dir() {
        for entry in std::fs::read_dir(path).unwrap() {
            collect_files(&entry.unwrap().path(), files);
        }
    } else if path.is_file() {
        files.push(path.to_path_buf());
    }
}

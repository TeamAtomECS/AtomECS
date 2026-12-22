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
/// into `OUT_DIR`, as `<crate name>.spv`, with `_` for any `-` in the name. Tells Cargo to run the build script again
/// whenever a source file of the kernels changes, including those of local crates they use, such as AtomECS from a
/// path. Panics, stopping the build, if the kernels cannot be built.
pub fn build_kernels(kernel_crate: &str) {
    build_kernel_sets(kernel_crate, &[KernelSet::Plain]);
}

/// As [build_kernels], building each of `sets` into `OUT_DIR`.
pub fn build_kernel_sets(kernel_crate: &str, sets: &[KernelSet]) {
    let manifest_dir = PathBuf::from(env("CARGO_MANIFEST_DIR"));
    let kernel_crate = manifest_dir.join(kernel_crate);
    let out_dir = PathBuf::from(env("OUT_DIR"));
    let work_dir = work_dir(&out_dir);
    for file in ["Cargo.toml", "Cargo.lock"] {
        println!(
            "cargo:rerun-if-changed={}",
            kernel_crate.join(file).display()
        );
    }
    let mut watched = std::collections::BTreeSet::new();
    for set in sets {
        let built = compile(&kernel_crate, *set, &work_dir);
        for source in sources(&built.dep_info, &work_dir) {
            if watched.insert(source.clone()) {
                println!("cargo:rerun-if-changed={}", source.display());
            }
        }
        let file = out_dir.join(set.file_name(&built.crate_name));
        std::fs::copy(&built.spv, &file).unwrap_or_else(|e| {
            panic!(
                "could not copy kernels from {} to {}: {e}",
                built.spv.display(),
                file.display()
            )
        });
    }
}

/// A set of kernels compiled by [compile]
pub struct Compiled {
    /// The file of kernels
    pub spv: PathBuf,
    /// The name of the crate of kernels, with `_` for each `-`, as Rust spells it
    pub crate_name: String,
    /// The file, written by Cargo, that lists every file the kernels were compiled from
    pub dep_info: PathBuf,
}

/// Compiles one set of kernels from the crate of kernels in `kernel_crate` with `cargo-gpu`, working in `work_dir`.
pub fn compile(kernel_crate: &Path, set: KernelSet, work_dir: &Path) -> Compiled {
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
    let spv = match spv.as_slice() {
        [file] => file.clone(),
        _ => panic!(
            "expected one file of kernels from {}, found {spv:?}",
            kernel_crate.display()
        ),
    };
    let crate_name = spv.file_stem().unwrap().to_string_lossy().into_owned();
    // Cargo writes it next to the kernels it builds, in `<target>/spirv-builder/<GPU target>/release`.
    let dep_info_name = format!("{crate_name}.spv.d");
    let dep_info = std::fs::read_dir(work_dir.join("target").join("spirv-builder"))
        .into_iter()
        .flatten()
        .map(|entry| entry.unwrap().path().join("release").join(&dep_info_name))
        .find(|path| path.is_file())
        .unwrap_or_else(|| {
            panic!(
                "found no {dep_info_name} for the kernels in {}",
                kernel_crate.display()
            )
        });
    Compiled {
        spv,
        crate_name,
        dep_info,
    }
}

/// The files listed in the dep-info file `dep_info` that can change: not those built in `work_dir`, nor those of
/// packages Cargo downloaded.
fn sources(dep_info: &Path, work_dir: &Path) -> Vec<PathBuf> {
    let text = std::fs::read_to_string(dep_info)
        .unwrap_or_else(|e| panic!("could not read {}: {e}", dep_info.display()));
    let mut files = vec![];
    // Each line is `<target>: <file> <file> ...`, with a backslash before any space in a path.
    for line in text.lines() {
        let Some((_, list)) = line.split_once(": ") else {
            continue;
        };
        let list = list.replace("\\ ", "\n");
        for file in list.split(' ').filter(|f| !f.is_empty()) {
            let file = PathBuf::from(file.replace('\n', " "));
            let in_cargo_home = ["registry", "git"]
                .iter()
                .any(|dir| file.starts_with(cargo_home().join(dir)));
            if !file.starts_with(work_dir) && !in_cargo_home {
                files.push(file);
            }
        }
    }
    files
}

/// Where Cargo keeps the packages it downloads
fn cargo_home() -> PathBuf {
    std::env::var_os("CARGO_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".cargo")))
        .or_else(|| std::env::var_os("USERPROFILE").map(|home| PathBuf::from(home).join(".cargo")))
        .unwrap_or_default()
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

/// FNV-1a, 64 bits, in hexadecimal: a short name made from a path.
fn fnv(bytes: &[u8]) -> String {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in bytes {
        hash ^= *byte as u64;
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    format!("{hash:016x}")
}

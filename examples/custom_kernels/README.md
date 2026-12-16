# Physics of your own, on the GPU

AtomECS runs its own physics on the GPU with kernels it ships. Physics of your own, such as a new transition or a new
force, needs kernels of its own. This example adds both: the caesium D2 transition, and a harmonic trap.

| | |
|---|---|
| `kernels/` | The physics, written once with `#[per_atom]` and `#[gpu_component]`, and the line that makes the kernels of each function or transition. Compiled for the CPU, and into GPU kernels. |
| `build.rs` | Builds the kernels with `atomecs_build::build_kernels("kernels")`, whenever `kernels/` (or AtomECS, if used from a path) changes. |
| `src/main.rs` | The simulation. Gives the kernels to the GPU with `GpuPlugin::default().with_kernels(atomecs::include_kernels!("custom_kernels_physics"))`. |

```sh
cargo install cargo-gpu --version 0.11.0   # once; the first build then takes several minutes
cargo run --release                        # on the GPU
cargo run --release -- cpu                 # on the CPU
```

The crate of kernels has its own `[workspace]`, as `cargo-gpu` builds it with a compiler of its own, and the app
excludes it from its workspace. It needs `bevy` as a dependency for the CPU only, and `atomecs-kernels` under the name
`atomecs`. If the kernels do not build, neither does the app: old kernels are never used.

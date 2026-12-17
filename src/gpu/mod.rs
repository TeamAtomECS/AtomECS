//! Runs `#[per_atom]` systems on a GPU. Needs the `gpu` feature.
//!
//! ```no_run
//! # use bevy::prelude::*;
//! let mut app = App::new();
//! // ... plugins and entities, as for the CPU ...
//! app.add_plugins(atomecs::gpu::GpuPlugin::default());
//! app.update();
//! ```
//!
//! Nothing else changes. Each [crate::per_atom] system records what it would have done, and the GPU does it later, with
//! as many systems as possible joined into one kernel. Before any other system that looks at atoms, such as one that
//! writes positions to a file, the GPU catches up and the values the system uses are copied back, so it sees exactly
//! what it would have seen on the CPU. All work is finished by the end of [Update].
//!
//! To read atoms from outside a system, after `app.update()`, call [sync] first.
//!
//! # Kernels
//!
//! The kernels of AtomECS, for the transitions that come with it, are built with AtomECS when the `gpu` feature is on.
//! This needs `cargo-gpu`: `cargo install cargo-gpu --version 0.11.0`. The first build fetches the compiler that
//! rust-gpu needs, and takes several minutes; later builds only rebuild kernels whose source has changed. A function or transition of your own
//! needs kernels of its own, made in a crate of kernels and built by `atomecs_build` from your `build.rs`. Give them to
//! [GpuPlugin::with_kernels] with [include_kernels](crate::include_kernels). `examples/custom_kernels` shows how.
//!
//! # Choosing a GPU
//!
//! The first discrete GPU is used, or else the first GPU of any kind. Set the environment variable `ATOMECS_GPU` to part
//! of an adapter's name to choose another, such as `llvmpipe` for a software GPU.
//!
//! # Values the GPU does not keep
//!
//! The [GpuGraph], made from the schedule, says in what order the step uses each value. A kernel stores a value only
//! if something may read it later: a function or CPU system later in the step, or the next step, unless a clear
//! ([clear_values](crate::clear::clear_values)) that runs every step sets it first. So a component that is cleared
//! each step, and that no CPU system reads after its clear, lives only while the GPU works on a step. [sync] does not
//! read it back, and says so in the log at the `debug` level. To read one outside systems, ask for it with
//! [GpuPlugin::read_on_cpu].
//!
//! # Removing atoms
//!
//! Kernels leave out an atom as soon as one raises its [RemovalRequested] flag. Its entity is despawned at the next
//! sync, so that no CPU system that looks at atoms sees it, and every few steps, as
//! [GpuSyncConfiguration::gpu_atom_removal] says (every 10 by default), so that new atoms can take its entity. A CPU
//! system that looks at atoms waits for the GPU, so give one that only acts in some steps a run condition that says
//! so: its sync then only runs in those steps.
//!
//! # Seeing what happens
//!
//! [Gpu::syncs] lists where the CPU waits for the GPU, and why, [Gpu::log] the functions in each kernel, and
//! [Gpu::graph] the step in order. Set `ATOMECS_GPU_WGSL` to a directory to save each kernel's WGSL there.
mod graph;
mod join;
mod register_plan;
mod sync;

use crate::destructor::RemovalRequested;
use crate::record::{slot, Column, GpuQueue, Key, Op, Stage};
use bevy::ecs::component::ComponentId;
use bevy::prelude::*;
pub use graph::GpuGraph;
use graph::{KernelEnd, PerAtomValueKind, RegisterScope};
use join::{data, Buf, Context, Data, Joined, Library, HAS_WORDS};
use std::any::TypeId;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque};
use std::sync::Arc;
use wgpu::util::DeviceExt;

/// The kernels of AtomECS, compiled from `kernels/shaders` by `build.rs`, for any GPU.
pub const KERNELS: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/atomecs_shaders.spv"));
/// The same, built with `--capabilities Int64`, for GPUs with 64-bit integers. Random numbers are faster.
pub const KERNELS_INT64: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/atomecs_shaders_int64.spv"));

/// Runs `#[per_atom]` systems on a GPU. See [crate::gpu].
#[derive(Default)]
pub struct GpuPlugin {
    /// A user's own kernels
    kernels: Vec<Vec<u8>>,
    /// Components to keep for reading outside systems
    read_on_cpu: Vec<TypeId>,
}
impl GpuPlugin {
    /// Keeps `T` up to date for reading outside systems, such as after [sync]. Systems that read `T` keep it anyway.
    ///
    /// Without this, a component that is cleared each step before it is used, and that no system reads on the CPU,
    /// is not stored by the GPU: [sync] does not read it back, and says so in the log at the `debug` level.
    pub fn read_on_cpu<T: Component>(mut self) -> Self {
        self.read_on_cpu.push(TypeId::of::<T>());
        self
    }
    /// Adds kernels of your own, as compiled SPIR-V.
    pub fn with_kernels(mut self, spirv: Vec<u8>) -> Self {
        self.kernels.push(spirv);
        self
    }
}
impl Plugin for GpuPlugin {
    fn build(&self, app: &mut App) {
        app.insert_resource(GpuQueue::default());
        app.init_resource::<GpuSyncConfiguration>();
        let mut gpu = Gpu::new(&self.kernels);
        gpu.read_on_cpu.extend(&self.read_on_cpu);
        app.insert_resource(gpu);
        app.edit_schedule(Update, |schedule| {
            schedule.add_build_pass(sync::SyncPass::default());
        });
    }
}

/// The kernels built by `atomecs_build::build_kernels` from the crate of kernels named `$name`, for
/// [GpuPlugin::with_kernels].
///
/// ```ignore
/// app.add_plugins(GpuPlugin::default().with_kernels(atomecs::include_kernels!("my_kernels")));
/// ```
#[macro_export]
macro_rules! include_kernels {
    ($name:literal) => {
        include_bytes!(concat!(env!("OUT_DIR"), "/", $name, ".spv")).to_vec()
    };
}

/// Copies everything that the GPU has changed into Bevy. For use outside systems, such as after `app.update()`.
pub fn sync(world: &mut World) {
    sync::sync(world, KernelEnd::OutsideSchedule, &[], &[], true, false);
}

struct Kernel {
    joined: Joined,
    pipe: wgpu::ComputePipeline,
}

/// Which copy is newer
#[derive(Clone, Copy, PartialEq, Debug)]
enum Newer {
    Neither,
    Cpu,
    Gpu,
    /// No copy is current. The GPU did not store it, as nothing reads it before it is next cleared.
    Nowhere,
}

struct Col {
    info: Column,
    size: usize,
    buf: Option<wgpu::Buffer>,
    newer: Newer,
}

/// What the GPU backend has done so far.
#[derive(Default, Clone, Debug)]
pub struct Counts {
    /// Kernels run
    pub dispatched: usize,
    /// Kernels made
    pub joined: usize,
    /// Most buffers that one kernel used
    pub most_buffers: usize,
    /// Columns copied to Bevy
    pub downloads: usize,
    /// Columns copied from Bevy in full
    pub full_uploads: usize,
    /// Time the CPU spent waiting for the GPU
    pub waited: std::time::Duration,
    /// Time spent sending work to the GPU, including waits
    pub flushing: std::time::Duration,
    /// Bytes of each atom read and written by the last kernel, besides presence bits
    pub bytes_per_atom: (usize, usize),
}

/// The GPU, and its copy of the atoms.
#[derive(Resource)]
pub struct Gpu {
    device: wgpu::Device,
    queue: wgpu::Queue,
    /// The name of the adapter
    pub name: String,
    /// The driver of the adapter, its version, and the graphics API it is used through, such as Vulkan
    pub driver: String,
    /// Whether kernels use 64-bit integers
    pub int64: bool,
    library: Library,
    scatter: wgpu::ComputePipeline,
    list_raised: wgpu::ComputePipeline,
    kernels: HashMap<String, Arc<Kernel>>,
    /// Values that are the same for all atoms, with what was last sent
    small: HashMap<Buf, (wgpu::Buffer, Vec<u8>)>,
    columns: BTreeMap<Data, Col>,
    /// `HAS_WORDS` per slot
    has: wgpu::Buffer,
    /// `AtomNumber` per slot
    number: wgpu::Buffer,
    slots: Vec<Option<(Entity, u32)>>,
    words: Vec<[u32; HAS_WORDS]>,
    /// Components that some atoms may lack, and their bit
    bits: HashMap<TypeId, u32>,
    checked: HashSet<TypeId>,
    /// Most lasers (or other entities) there have been
    others: HashMap<TypeId, usize>,
    /// Linked values written in this step, which later kernels of the step read
    earlier: HashSet<Data>,
    in_flight: VecDeque<wgpu::SubmissionIndex>,
    /// Components to keep for reading outside systems
    read_on_cpu: HashSet<TypeId>,
    /// Values not stored that have been asked for, and logged
    logged_not_kept: HashSet<Data>,
    /// Steps since removed atoms were last despawned for [GpuSyncConfiguration::gpu_atom_removal]
    steps_since_atom_removal: u32,
    /// The order in which the step uses each value, from the schedule. Its `Display` lists it.
    pub graph: GpuGraph,
    pub counts: Counts,
    /// The functions in each kernel made, in order
    pub log: Vec<String>,
    /// Where syncs were put, and what they copy to the CPU
    pub syncs: Vec<String>,
}

const USAGE: wgpu::BufferUsages = wgpu::BufferUsages::STORAGE
    .union(wgpu::BufferUsages::COPY_DST)
    .union(wgpu::BufferUsages::COPY_SRC);

fn buffer(d: &wgpu::Device, size: usize) -> wgpu::Buffer {
    d.create_buffer(&wgpu::BufferDescriptor {
        label: None,
        size: size.max(16) as u64,
        mapped_at_creation: false,
        usage: USAGE,
    })
}

fn le(v: &[u32]) -> Vec<u8> {
    v.iter().flat_map(|x| x.to_le_bytes()).collect()
}

fn compute(d: &wgpu::Device, wgsl: &str) -> wgpu::ComputePipeline {
    let module = d.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: None,
        source: wgpu::ShaderSource::Wgsl(wgsl.into()),
    });
    d.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
        label: None,
        layout: None,
        module: &module,
        entry_point: Some("main"),
        compilation_options: Default::default(),
        cache: None,
    })
}

/// Puts values into chosen slots.
const SCATTER: &str = "
@group(0) @binding(0) var<storage, read> slots: array<u32>;
@group(0) @binding(1) var<storage, read> values: array<u32>;
@group(0) @binding(2) var<storage, read_write> column: array<u32>;
@compute @workgroup_size(64) fn main(@builtin(global_invocation_id) id: vec3<u32>) {
  let n = arrayLength(&slots);
  if id.x >= n { return; }
  let words = arrayLength(&values) / n;
  let s = slots[id.x];
  for (var k = 0u; k < words; k++) { column[s * words + k] = values[id.x * words + k]; }
}";

/// Lists the slots whose flag is raised, in any order.
const LIST_RAISED: &str = "
@group(0) @binding(0) var<storage, read> flags: array<u32>;
@group(0) @binding(1) var<storage, read_write> count: atomic<u32>;
@group(0) @binding(2) var<storage, read_write> raised: array<u32>;
@compute @workgroup_size(64) fn main(@builtin(global_invocation_id) id: vec3<u32>) {
  if id.x >= arrayLength(&raised) || flags[id.x] == 0u { return; }
  raised[atomicAdd(&count, 1u)] = id.x;
}";

/// Most steps that the CPU may run ahead of the GPU
const AHEAD: usize = 24;

/// When the GPU backend despawns atoms that kernels removed, besides before CPU systems that look at atoms and at
/// [sync]. Each time, the CPU waits for the GPU.
#[derive(Resource, Clone, Copy, Debug, Default)]
pub struct GpuSyncConfiguration {
    /// How often removed atoms are despawned, so that new atoms can take their entities, and so their slots on the
    /// GPU
    pub gpu_atom_removal: AtomRemovalSyncFrequency,
}

/// How often the GPU backend despawns atoms that kernels removed, besides before CPU systems that look at atoms and
/// at [sync]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AtomRemovalSyncFrequency {
    /// Only before CPU systems that look at atoms, and at [sync]. If neither happens while atoms are made, the entities
    /// of removed atoms are never reused, and the GPU's buffers grow.
    Disabled,
    /// At the end of every this many steps. Must be at least 1.
    EveryNSteps(u32),
}
impl Default for AtomRemovalSyncFrequency {
    fn default() -> Self {
        AtomRemovalSyncFrequency::EveryNSteps(10)
    }
}

/// The value of [RemovalRequested] of each atom
fn removal_requested() -> Data {
    (Key::Atom(TypeId::of::<RemovalRequested>()), None)
}

impl Gpu {
    /// Opens the GPU. See [crate::gpu] for which one. `spirv`: kernels besides those of AtomECS.
    pub fn new(spirv: &[Vec<u8>]) -> Self {
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
            backends: wgpu::Backends::VULKAN,
            ..wgpu::InstanceDescriptor::new_without_display_handle()
        });
        let adapters = pollster::block_on(instance.enumerate_adapters(wgpu::Backends::VULKAN));
        let adapter = match std::env::var("ATOMECS_GPU") {
            Ok(want) => adapters
                .into_iter()
                .find(|a| a.get_info().name.contains(&want))
                .unwrap_or_else(|| panic!("no GPU called `{want}`, as asked by ATOMECS_GPU")),
            Err(_) => {
                let discrete =
                    |a: &wgpu::Adapter| a.get_info().device_type == wgpu::DeviceType::DiscreteGpu;
                let gpu = |a: &wgpu::Adapter| a.get_info().device_type != wgpu::DeviceType::Cpu;
                let pick = adapters
                    .iter()
                    .position(discrete)
                    .or(adapters.iter().position(gpu));
                adapters
                    .into_iter()
                    .nth(pick.expect(
                        "no GPU found through Vulkan; set ATOMECS_GPU to use a software one",
                    ))
                    .unwrap()
            }
        };
        // 64-bit integers make random numbers faster. `ATOMECS_GPU_INT64=off` does without, to compare.
        let int64 = adapter.features().contains(wgpu::Features::SHADER_INT64)
            && std::env::var("ATOMECS_GPU_INT64").as_deref() != Ok("off");
        let mut all = vec![if int64 { KERNELS_INT64 } else { KERNELS }.to_vec()];
        all.extend(spirv.iter().cloned());
        let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            label: None,
            required_features: if int64 {
                wgpu::Features::SHADER_INT64
            } else {
                wgpu::Features::empty()
            },
            required_limits: adapter.limits(),
            ..Default::default()
        }))
        .expect("could not open the GPU");
        let (scatter, list_raised, has, number) = (
            compute(&device, SCATTER),
            compute(&device, LIST_RAISED),
            buffer(&device, 0),
            buffer(&device, 0),
        );
        Gpu {
            device,
            queue,
            name: adapter.get_info().name,
            driver: {
                let info = adapter.get_info();
                format!("{} {} ({:?})", info.driver, info.driver_info, info.backend)
            },
            library: Library::new(&all),
            int64,
            scatter,
            list_raised,
            kernels: Default::default(),
            small: Default::default(),
            columns: Default::default(),
            has,
            number,
            slots: vec![],
            words: vec![],
            bits: Default::default(),
            checked: Default::default(),
            others: Default::default(),
            earlier: Default::default(),
            in_flight: Default::default(),
            // Kernels skip atoms whose removal is requested, so every atom must have its flag, and keep it.
            read_on_cpu: [TypeId::of::<RemovalRequested>()].into(),
            logged_not_kept: Default::default(),
            steps_since_atom_removal: 0,
            graph: Default::default(),
            counts: Default::default(),
            log: vec![],
            syncs: vec![],
        }
    }

    fn write(&self, v: &[u8]) -> wgpu::Buffer {
        self.device
            .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: None,
                contents: v,
                usage: USAGE,
            })
    }

    fn submit(&mut self, e: wgpu::CommandEncoder) {
        let i = self.queue.submit([e.finish()]);
        self.in_flight.push_back(i);
    }

    fn run(
        &self,
        e: &mut wgpu::CommandEncoder,
        pipe: &wgpu::ComputePipeline,
        bufs: &[&wgpu::Buffer],
        groups: usize,
    ) {
        let entries: Vec<_> = bufs
            .iter()
            .enumerate()
            .map(|(i, b)| wgpu::BindGroupEntry {
                binding: i as u32,
                resource: b.as_entire_binding(),
            })
            .collect();
        let bind = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: None,
            layout: &pipe.get_bind_group_layout(0),
            entries: &entries,
        });
        let mut c = e.begin_compute_pass(&Default::default());
        c.set_pipeline(pipe);
        c.set_bind_group(0, &bind, &[]);
        c.dispatch_workgroups(groups as u32, 1, 1);
    }

    fn wait(&mut self) {
        let t = std::time::Instant::now();
        self.device
            .poll(wgpu::PollType::wait_indefinitely())
            .unwrap();
        self.counts.waited += t.elapsed();
        self.in_flight.clear();
    }

    /// Room for this many slots. Grows by doubling, so rarely.
    fn reserve(&mut self, n: usize) {
        if n <= self.slots.len() {
            return;
        }
        let (old, n) = (self.slots.len(), n.next_power_of_two().max(1024));
        self.slots.resize(n, None);
        self.words.resize(n, [0; HAS_WORDS]);
        let d = self.device.clone();
        let mut e = d.create_command_encoder(&Default::default());
        let mut grow = |b: &mut wgpu::Buffer, size: usize| {
            let new = buffer(&d, size * n);
            if old * size > 0 {
                e.copy_buffer_to_buffer(b, 0, &new, 0, (old * size) as u64);
            }
            *b = new;
        };
        grow(&mut self.has, 4 * HAS_WORDS);
        grow(&mut self.number, 4);
        for c in self.columns.values_mut() {
            if let Some(b) = &mut c.buf {
                grow(b, c.size)
            }
        }
        self.submit(e);
    }

    /// Whether atom `e` has component `t`.
    fn has(w: &World, e: Entity, t: TypeId) -> bool {
        w.components()
            .get_id(t)
            .is_some_and(|id| w.get_entity(e).is_ok_and(|e| e.contains_id(id)))
    }

    /// Dispatches everything recorded, in order. `kernel_end`: where in the step the last kernel ends.
    fn flush(&mut self, w: &mut World, kernel_end: KernelEnd) {
        let t = std::time::Instant::now();
        self.flush_inner(w, kernel_end);
        self.counts.flushing += t.elapsed();
    }

    /// A CPU system, or the user through [GpuPlugin::read_on_cpu], may read the value.
    fn may_be_read_on_cpu(&self, w: &World, value: &Data) -> bool {
        let cpu = self.columns[value].info.cpu;
        self.read_on_cpu.contains(&cpu)
            || w.components()
                .get_id(cpu)
                .is_some_and(|c| self.graph.may_be_read_on_cpu(c))
    }

    fn flush_inner(&mut self, w: &mut World, kernel_end: KernelEnd) {
        let ops = {
            let mut queue = w.resource_mut::<GpuQueue>();
            queue.spawned_or_despawned.clear();
            canonical(std::mem::take(queue.ops.get_mut().unwrap()))
        };
        for o in &ops {
            if let Op::Stage(s) = o {
                self.library.check(s);
                self.learn(w, s);
            }
        }
        // The values that the function of each op uses. A kernel that ends before later functions of this flush keeps
        // them for those functions.
        let values_used_by_op: Vec<Vec<Data>> = ops
            .iter()
            .map(|o| match o {
                Op::Stage(s) => (0..s.args.len()).map(|a| data(s, a)).collect(),
                _ => vec![],
            })
            .collect();
        // The functions of this flush: their op index, and how they use their values.
        let uses_by_function: Vec<(usize, &Vec<Data>, FirstUse)> = ops
            .iter()
            .enumerate()
            .filter_map(|(op_index, o)| match o {
                Op::Stage(s) => Some((
                    op_index,
                    &values_used_by_op[op_index],
                    match s.clear {
                        true => FirstUse::Clears,
                        false => FirstUse::MayRead,
                    },
                )),
                _ => None,
            })
            .collect();
        // How the functions from `op_index` on first use each value.
        let first_uses = |op_index: usize| -> BTreeMap<Data, FirstUse> {
            let mut first = BTreeMap::new();
            for (_, values, first_use) in uses_by_function.iter().filter(|(i, ..)| *i >= op_index) {
                for value in values.iter() {
                    first.entry(*value).or_insert(*first_use);
                }
            }
            first
        };
        let mut next_op_index: usize;
        // Changes to atoms since the last function
        let mut changes = Changes::default();
        let mut chunk: Vec<Stage> = vec![];
        // One kernel sees one value of each resource and laser.
        let mut seen: HashMap<(Data, usize), Vec<u8>> = HashMap::new();
        macro_rules! dispatch {
            () => {
                if !chunk.is_empty() {
                    let used_later: BTreeSet<Data> = values_used_by_op[next_op_index..]
                        .iter()
                        .flatten()
                        .copied()
                        .collect();
                    self.dispatch(w, &chunk, kernel_end, &used_later);
                    chunk.clear();
                    seen.clear();
                }
            };
        }
        for (op_index, op) in ops.into_iter().enumerate() {
            next_op_index = op_index;
            match op {
                Op::Stage(s) => {
                    self.change(w, &mut changes, &first_uses(op_index), kernel_end);
                    let mut values = vec![];
                    for (i, a) in s.args.iter().enumerate() {
                        match a.key {
                            // For a field, its version
                            Key::Resource(_) | Key::Random | Key::Field(_) => {
                                values.push(((data(&s, i), 0), a.value.clone()))
                            }
                            Key::Other(_) => {
                                let positions = &s.over.as_ref().unwrap().positions;
                                for (p, v) in positions.iter().zip(a.value.chunks(a.size.max(1))) {
                                    values.push(((data(&s, i), *p), v.to_vec()))
                                }
                            }
                            _ => {}
                        }
                    }
                    if values
                        .iter()
                        .any(|(k, v)| seen.get(k).is_some_and(|o| o != v))
                    {
                        dispatch!();
                    }
                    seen.extend(values);
                    chunk.push(*s);
                }
                Op::Spawn(e, n) => {
                    dispatch!();
                    let s = slot(e);
                    self.reserve(s + 1);
                    self.slots[s] = Some((e, n));
                    let mut words = [0; HAS_WORDS];
                    words[0] = 1;
                    for (t, b) in &self.bits {
                        if Self::has(w, e, *t) {
                            words[*b as usize / 32] |= 1 << (b % 32);
                        }
                    }
                    self.words[s] = words;
                    changes.new.insert(s, e);
                    changes.touched.insert(s);
                }
                Op::Despawn(e, n) => {
                    if self.slots.get(slot(e)).is_some_and(|x| *x == Some((e, n))) {
                        dispatch!();
                        let s = slot(e);
                        self.slots[s] = None;
                        self.words[s] = [0; HAS_WORDS];
                        changes.new.remove(&s);
                        changes.touched.insert(s);
                    }
                }
                Op::Insert(e, t) | Op::Remove(e, t)
                    if self
                        .slots
                        .get(slot(e))
                        .is_some_and(|x| x.is_some_and(|x| x.0 == e)) =>
                {
                    dispatch!();
                    let s = slot(e);
                    let insert = matches!(op, Op::Insert(..));
                    if let Some(b) = self.bits.get(&t) {
                        let (word, bit) = (*b as usize / 32, b % 32);
                        match insert {
                            true => self.words[s][word] |= 1 << bit,
                            false => self.words[s][word] &= !(1 << bit),
                        }
                        changes.touched.insert(s);
                    }
                    if insert {
                        changes.inserted.entry(t).or_default().push(e);
                    }
                }
                _ => {}
            }
        }
        next_op_index = values_used_by_op.len();
        dispatch!();
        self.change(w, &mut changes, &BTreeMap::new(), kernel_end);
        if kernel_end == KernelEnd::EndOfStep {
            // Linked values start again in each step.
            let linked: Vec<Data> = self
                .columns
                .keys()
                .filter(|d| matches!(d.0, Key::Linked(_)))
                .copied()
                .collect();
            for d in linked {
                let gone = self.earlier.remove(&d) && !self.may_be_read_on_cpu(w, &d);
                let c = self.columns.get_mut(&d).unwrap();
                if gone || c.newer == Newer::Nowhere {
                    c.newer = Newer::Neither;
                }
            }
            // Let the CPU run at most a few steps ahead.
            while self.in_flight.len() > AHEAD {
                let i = self.in_flight.pop_front().unwrap();
                if self.in_flight.len() == AHEAD {
                    let t = std::time::Instant::now();
                    self.device
                        .poll(wgpu::PollType::Wait {
                            submission_index: Some(i),
                            timeout: None,
                        })
                        .unwrap();
                    self.counts.waited += t.elapsed();
                }
            }
        }
    }

    /// Meets the components of a function for the first time.
    fn learn(&mut self, w: &mut World, s: &Stage) {
        let mut types = vec![];
        s.filter.components(&mut types);
        for watch in &s.watch {
            if self.checked.insert(watch.ty) {
                (watch.add)(w);
            }
        }
        for (i, a) in s.args.iter().enumerate() {
            if let Key::Atom(x) = a.key {
                types.push(x);
                if let Some(c) = a.column {
                    if self.checked.insert(x) {
                        (c.watch.add)(w);
                    }
                }
            }
            let d = data(s, i);
            let value_kind = match d.0 {
                Key::Atom(_) => Some(PerAtomValueKind::Atom),
                Key::Linked(_) => Some(PerAtomValueKind::Linked),
                _ => None,
            };
            if let (Some(info), Some(value_kind)) = (a.column, value_kind) {
                if let Some(c) = w.components().get_id(info.cpu) {
                    self.graph.record_value_kind(c, value_kind);
                }
            }
            if let (Some(info), false) = (a.column, self.columns.contains_key(&d)) {
                self.columns.insert(
                    d,
                    Col {
                        info,
                        size: a.size,
                        buf: None,
                        newer: Newer::Neither,
                    },
                );
            }
        }
        for t in types {
            if t == TypeId::of::<crate::atom::Atom>() || self.bits.contains_key(&t) {
                continue;
            }
            let bit = self.bits.len() as u32 + 1;
            assert!(
                (bit as usize) < 32 * HAS_WORDS,
                "more than {} components of atoms in filters and arguments",
                32 * HAS_WORDS - 1
            );
            self.bits.insert(t, bit);
            for (s, x) in self.slots.iter().enumerate() {
                if let Some((e, _)) = x {
                    if Self::has(w, *e, t) {
                        self.words[s][bit as usize / 32] |= 1 << (bit % 32);
                    }
                }
            }
            if !self.slots.is_empty() {
                let words: Vec<u32> = self.words.iter().flatten().copied().collect();
                self.queue.write_buffer(&self.has, 0, &le(&words));
            }
        }
    }

    /// Sends new atoms, new components, and which atoms exist. `first_uses`: how the functions still to run in this
    /// flush first use each value; `kernel_end`: where the last kernel of the flush ends.
    fn change(
        &mut self,
        w: &mut World,
        c: &mut Changes,
        first_uses: &BTreeMap<Data, FirstUse>,
        kernel_end: KernelEnd,
    ) {
        if c.touched.is_empty() && c.inserted.is_empty() && c.new.is_empty() {
            return;
        }
        let d = self.device.clone();
        let mut e = d.create_command_encoder(&Default::default());
        let pipe = self.scatter.clone();
        let list = |g: &Gpu, s: &mut dyn Iterator<Item = usize>| {
            g.write(&le(&s.map(|s| s as u32).collect::<Vec<_>>()))
        };
        if !c.touched.is_empty() {
            let l = list(self, &mut c.touched.iter().copied());
            let words: Vec<u32> = c.touched.iter().flat_map(|s| self.words[*s]).collect();
            let v = self.write(&le(&words));
            self.run(
                &mut e,
                &pipe,
                &[&l, &v, &self.has],
                c.touched.len().div_ceil(64),
            );
        }
        let atoms: Vec<Entity> = c.new.values().copied().collect();
        if !atoms.is_empty() {
            let l = list(self, &mut c.new.keys().copied());
            let v = self.write(&le(&c
                .new
                .keys()
                .map(|s| self.slots[*s].unwrap().1)
                .collect::<Vec<_>>()));
            self.run(
                &mut e,
                &pipe,
                &[&l, &v, &self.number],
                atoms.len().div_ceil(64),
            );
            // The slot may have belonged to another atom, so each value is set, unless it is cleared before it is read:
            // by a function of this flush, or, as the graph knows, after the flush. That includes linked values, if
            // they are needed later in this step.
            let read_before_cleared = |d: &Data, c: &Col| match d.0 {
                Key::Atom(_) => match first_uses.get(d) {
                    Some(first_use) => *first_use == FirstUse::MayRead,
                    None => w.components().get_id(c.info.cpu).is_none_or(|id| {
                        self.graph.get_scope_of_register(kernel_end, id) == RegisterScope::Persisted
                    }),
                },
                _ => self.earlier.contains(d),
            };
            let cols: Vec<(wgpu::Buffer, Column, usize)> = self
                .columns
                .iter()
                .filter(|(d, c)| {
                    c.newer != Newer::Cpu
                        && c.size > 0
                        && (read_before_cleared(d, c) || self.may_be_read_on_cpu(w, d))
                })
                .filter_map(|(_, c)| c.buf.clone().map(|b| (b, c.info, c.size)))
                .collect();
            for (buf, info, size) in cols {
                let mut v = vec![0; size * atoms.len()];
                (info.some)(w, &atoms, &mut v);
                let v = self.write(&v);
                self.run(&mut e, &pipe, &[&l, &v, &buf], atoms.len().div_ceil(64));
            }
        }
        for (t, entities) in c.inserted.iter() {
            let Some(col) = self.columns.get(&(Key::Atom(*t), None)) else {
                continue;
            };
            let (Some(buf), false) = (col.buf.clone(), col.newer == Newer::Cpu || col.size == 0)
            else {
                continue;
            };
            let mut entities: Vec<Entity> = entities
                .iter()
                .copied()
                .filter(|e| w.get_entity(*e).is_ok())
                .collect();
            entities.sort();
            entities.dedup();
            if entities.is_empty() {
                continue;
            }
            let mut v = vec![0; col.size * entities.len()];
            (col.info.some)(w, &entities, &mut v);
            let (l, v) = (
                list(self, &mut entities.iter().map(|e| slot(*e))),
                self.write(&v),
            );
            self.run(&mut e, &pipe, &[&l, &v, &buf], entities.len().div_ceil(64));
        }
        self.submit(e);
        *c = Changes::default();
    }

    fn small(&mut self, b: Buf, v: Vec<u8>) {
        match self.small.get_mut(&b) {
            Some((_, old)) if *old == v => {}
            Some((buf, old)) if buf.size() as usize >= v.len() => {
                self.queue.write_buffer(buf, 0, &v);
                *old = v;
            }
            _ => {
                let buf = buffer(&self.device, v.len());
                self.queue.write_buffer(&buf, 0, &v);
                self.small.insert(b, (buf, v));
            }
        }
    }

    /// Sends the grids of a field to the GPU, unless they are there already. `version` is that of the field when it
    /// was recorded, and stands for its bytes, which are kept in the [GpuQueue].
    fn field(&mut self, w: &World, b: Buf, grids: TypeId, version: Vec<u8>) {
        if self.small.get(&b).is_some_and(|(_, old)| *old == version) {
            return;
        }
        let (latest, bytes) = w.resource::<GpuQueue>().fields.lock().unwrap()[&grids].clone();
        let buf = buffer(&self.device, bytes.len());
        self.queue.write_buffer(&buf, 0, &bytes);
        self.small.insert(b, (buf, latest.to_le_bytes().to_vec()));
    }

    /// `kernel_end`: where in the step the kernel ends. `used_later`: values that functions use which will be
    /// dispatched in later kernels before then.
    fn dispatch(
        &mut self,
        w: &mut World,
        stages: &[Stage],
        kernel_end: KernelEnd,
        used_later: &BTreeSet<Data>,
    ) {
        if self.slots.is_empty() {
            return;
        }
        let mut earlier: Vec<_> = self.earlier.iter().copied().collect();
        earlier.sort();
        // Values of atoms that something may read after this kernel
        let mut persisted = BTreeSet::new();
        for s in stages {
            for (i, a) in s.args.iter().enumerate() {
                let d = data(s, i);
                let (Some(c), Key::Atom(_) | Key::Linked(_)) = (a.column, d.0) else {
                    continue;
                };
                if self.columns[&d].newer == Newer::Nowhere && matches!(d.0, Key::Linked(_)) {
                    panic!(
                        "{} is used again in this step, but an earlier kernel did not keep it. This is a bug in \
                         atomecs.",
                        c.name
                    );
                }
                let scope = match w.components().get_id(c.cpu) {
                    Some(id) => self.graph.get_scope_of_register(kernel_end, id),
                    None => RegisterScope::Persisted,
                };
                if used_later.contains(&d)
                    || self.read_on_cpu.contains(&c.cpu)
                    || scope == RegisterScope::Persisted
                {
                    persisted.insert(d);
                }
            }
        }
        // Kernels skip atoms whose removal was requested, once something can request it.
        let removal_requested =
            Some(removal_requested()).filter(|d| self.columns.contains_key(d));
        let key = format!(
            "{:?} {earlier:?} {persisted:?} {:?} {removal_requested:?}",
            stages
                .iter()
                .map(|s| (
                    s.name,
                    &s.types,
                    &s.filter,
                    s.stream,
                    s.over.as_ref().map(|o| (o.group, o.limit))
                ))
                .collect::<Vec<_>>(),
            self.bits.len(),
        );
        let kernel = match self.kernels.get(&key) {
            Some(k) => k.clone(),
            None => {
                let joined = self.library.join(
                    stages,
                    &Context {
                        bits: &self.bits,
                        earlier: &self.earlier,
                        persisted: &persisted,
                        removal_requested,
                    },
                );
                if let Ok(dir) = std::env::var("ATOMECS_GPU_WGSL") {
                    let path = format!("{dir}/kernel_{}.wgsl", self.counts.joined);
                    std::fs::write(path, &joined.wgsl).expect("could not write ATOMECS_GPU_WGSL");
                }
                let pipe = compute(&self.device, &joined.wgsl);
                self.counts.joined += 1;
                self.counts.most_buffers = self.counts.most_buffers.max(joined.bufs.len());
                self.log.push(
                    stages
                        .iter()
                        .map(|s| {
                            s.name.to_string()
                                + &s.types.iter().map(|t| format!("<{t}>")).collect::<String>()
                        })
                        .collect::<Vec<_>>()
                        .join(" + "),
                );
                let k = Arc::new(Kernel { joined, pipe });
                self.kernels.insert(key, k.clone());
                k
            }
        };

        // Lasers, fields and resources, as they were when the functions ran
        for s in stages {
            if let Some(o) = &s.over {
                let n = self.others.entry(o.group).or_default();
                *n = o.positions.iter().map(|p| p + 1).max().unwrap_or(0).max(*n);
            }
        }
        let mut small: BTreeMap<Buf, Vec<u8>> = BTreeMap::new();
        // The type of the grids of each field, and its version
        let mut fields: BTreeMap<Buf, (TypeId, Vec<u8>)> = BTreeMap::new();
        let mut runs: BTreeMap<TypeId, Vec<u32>> = BTreeMap::new();
        let words = stages.len().div_ceil(32);
        for (i, s) in stages.iter().enumerate() {
            let n = s.over.as_ref().map(|o| self.others[&o.group]).unwrap_or(0);
            if let Some(o) = &s.over {
                // Runs over positions that have become empty too, so that their linked values return to the default.
                let r = runs
                    .entry(o.group)
                    .or_insert_with(|| [vec![n as u32], vec![0; n * words]].concat());
                for &p in &o.positions {
                    r[1 + p * words + i / 32] |= 1 << (i % 32);
                }
            }
            for (a, arg) in s.args.iter().enumerate() {
                let b = Buf::Data(data(s, a));
                match arg.key {
                    Key::Resource(_) | Key::Random => {
                        small.insert(b, arg.value.clone());
                    }
                    Key::Field(t) => {
                        fields.insert(b, (t, arg.value.clone()));
                    }
                    Key::Other(_) => {
                        let v = small.entry(b).or_insert_with(|| vec![0; n * arg.size]);
                        let positions = &s.over.as_ref().unwrap().positions;
                        for (&p, x) in positions.iter().zip(arg.value.chunks(arg.size.max(1))) {
                            v[p * arg.size..][..arg.size].copy_from_slice(x);
                        }
                    }
                    _ => {}
                }
            }
        }
        for (g, r) in runs {
            small.insert(Buf::Runs(g), le(&r));
        }
        for d in &kernel.joined.loaded {
            if self.columns[d].newer == Newer::Nowhere {
                panic!(
                    "{} is read, but an earlier kernel did not keep it, as the GpuGraph said nothing would read it. \
                     This is a bug in atomecs.",
                    self.columns[d].info.name
                );
            }
        }
        for b in &kernel.joined.bufs {
            if let Buf::Data(d @ (Key::Atom(_) | Key::Linked(_), _)) = b {
                self.upload(w, *d);
            } else if let Some(v) = small.remove(b) {
                self.small(*b, v)
            } else if let Some((t, version)) = fields.remove(b) {
                self.field(w, *b, t, version)
            }
        }
        let bufs: Vec<wgpu::Buffer> = kernel
            .joined
            .bufs
            .iter()
            .map(|b| {
                match b {
                    Buf::Has => &self.has,
                    Buf::Number => &self.number,
                    Buf::Data(d @ (Key::Atom(_) | Key::Linked(_), _)) => {
                        self.columns[d].buf.as_ref().unwrap()
                    }
                    b => &self.small[b].0,
                }
                .clone()
            })
            .collect();
        let mut e = self.device.create_command_encoder(&Default::default());
        self.run(
            &mut e,
            &kernel.pipe,
            &bufs.iter().collect::<Vec<_>>(),
            self.slots.len().div_ceil(256),
        );
        self.submit(e);
        self.counts.dispatched += 1;
        let size = |d: &Data| self.columns.get(d).map_or(0, |c| c.size);
        let atom = |d: &&Data| matches!(d.0, Key::Atom(_));
        self.counts.bytes_per_atom = (
            kernel.joined.loaded.iter().filter(atom).map(size).sum(),
            kernel.joined.written.iter().filter(atom).map(size).sum(),
        );
        for d in &kernel.joined.written {
            self.columns.get_mut(d).unwrap().newer = Newer::Gpu;
            if matches!(d.0, Key::Linked(_)) {
                self.earlier.insert(*d);
            }
        }
        for d in &kernel.joined.kernel_scoped {
            self.columns.get_mut(d).unwrap().newer = Newer::Nowhere;
        }
    }

    /// Makes sure that the GPU has the newest values. Columns are uploaded in full the first time, and after a CPU
    /// system writes to them.
    fn upload(&mut self, w: &mut World, d: Data) {
        let n = self.slots.len();
        let c = self.columns.get_mut(&d).unwrap();
        if c.buf.is_some() && c.newer != Newer::Cpu {
            return;
        }
        if c.buf.is_none() {
            c.buf = Some(buffer(&self.device, c.size * n));
            // Linked values are always written before they are read.
            if matches!(d.0, Key::Linked(_)) {
                return;
            }
        }
        let mut v = vec![0; c.size * n];
        (c.info.all)(w, &mut v);
        self.queue.write_buffer(c.buf.as_ref().unwrap(), 0, &v);
        c.newer = Newer::Neither;
        self.counts.full_uploads += 1;
    }

    fn read(&mut self, b: &wgpu::Buffer, n: u64) -> Vec<u8> {
        let staging = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: None,
            size: n,
            mapped_at_creation: false,
            usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
        });
        let mut e = self.device.create_command_encoder(&Default::default());
        e.copy_buffer_to_buffer(b, 0, &staging, 0, n);
        self.submit(e);
        staging.map_async(wgpu::MapMode::Read, .., |r| r.unwrap());
        self.wait();
        let v = staging.get_mapped_range(..).unwrap().to_vec();
        v
    }

    /// The atoms whose flag is raised, from the `flags` column of the first `used` slots. Only these are read back,
    /// which costs little when few are raised.
    fn list_raised(&mut self, flags: &wgpu::Buffer, used: usize) -> Vec<Entity> {
        let count = self.write(&le(&[0]));
        let raised = buffer(&self.device, used * 4);
        let mut e = self.device.create_command_encoder(&Default::default());
        let pipe = self.list_raised.clone();
        self.run(&mut e, &pipe, &[flags, &count, &raised], used.div_ceil(64));
        self.submit(e);
        let word =
            |bytes: &[u8]| u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]) as usize;
        let count = word(&self.read(&count, 4));
        if count == 0 {
            return vec![];
        }
        self.read(&raised, count as u64 * 4)
            .chunks_exact(4)
            .filter_map(|slot| self.slots.get(word(slot)).copied().flatten())
            .map(|(e, _)| e)
            .collect()
    }

    /// Despawns the atoms whose removal a kernel requested since this was last done. Until then, kernels skip them:
    /// they are frozen as they were when they left.
    fn despawn_removed(&mut self, w: &mut World) {
        let Some(c) = self.columns.get(&removal_requested()) else {
            return;
        };
        if c.newer != Newer::Gpu {
            return;
        }
        let flags = c.buf.clone().unwrap();
        let used = self
            .slots
            .iter()
            .rposition(|s| s.is_some())
            .map_or(0, |x| x + 1);
        let raised = match used {
            0 => vec![],
            _ => self.list_raised(&flags, used),
        };
        for entity in raised {
            if let Ok(atom) = w.get_entity_mut(entity) {
                atom.despawn();
            }
        }
        // The CPU has nothing to learn: the atoms with a raised flag are gone. Their slots keep the raised flag, so
        // that kernels skip them, until new atoms take them.
        self.columns.get_mut(&removal_requested()).unwrap().newer = Newer::Neither;
    }

    /// At the end of each step: despawns removed atoms as [GpuSyncConfiguration::gpu_atom_removal] says.
    fn end_step(&mut self, w: &mut World) {
        self.flush(w, KernelEnd::EndOfStep);
        let frequency = w
            .get_resource::<GpuSyncConfiguration>()
            .copied()
            .unwrap_or_default()
            .gpu_atom_removal;
        match frequency {
            AtomRemovalSyncFrequency::Disabled => {}
            AtomRemovalSyncFrequency::EveryNSteps(0) => panic!(
                "AtomRemovalSyncFrequency::EveryNSteps(0): use EveryNSteps(1) to despawn removed atoms in every step, or \
                 Disabled"
            ),
            AtomRemovalSyncFrequency::EveryNSteps(steps) => {
                self.steps_since_atom_removal += 1;
                if self.steps_since_atom_removal >= steps {
                    self.steps_since_atom_removal = 0;
                    self.despawn_removed(w);
                }
            }
        }
    }

    /// Copies to Bevy whatever the GPU has changed and the CPU is about to look at. `everything`: [sync] asks for
    /// every component, so values the GPU does not keep are skipped, and logged, rather than a panic.
    fn download(&mut self, w: &mut World, want: impl Fn(ComponentId) -> bool, everything: bool) {
        for (d, c) in &self.columns {
            if c.newer != Newer::Nowhere || !w.components().get_id(c.info.cpu).is_some_and(&want) {
                continue;
            }
            let why = "as it is cleared before any other use, and no system reads it before then";
            if !everything {
                panic!(
                    "{} is wanted on the CPU, but the GPU did not keep it, {why}. This is a bug in atomecs.",
                    c.info.name
                );
            }
            if self.logged_not_kept.insert(*d) {
                debug!(
                    "Automatic optimisation: {} is not kept by the GPU, {why}, so `sync` does not read it back. If \
                     you read it outside systems, keep it with `GpuPlugin::read_on_cpu`.",
                    c.info.name
                );
            }
        }
        let todo: Vec<Data> = self
            .columns
            .iter()
            .filter(|(_, c)| {
                c.newer == Newer::Gpu
                    && c.size > 0
                    && w.components().get_id(c.info.cpu).is_some_and(&want)
            })
            .map(|c| *c.0)
            .collect();
        for d in todo {
            let (b, info, size) = {
                let c = &self.columns[&d];
                (c.buf.clone().unwrap(), c.info, c.size)
            };
            let used = self
                .slots
                .iter()
                .rposition(|s| s.is_some())
                .map_or(0, |x| x + 1);
            if used == 0 {
                continue;
            }
            match info.raise {
                Some(raise) => {
                    let raised = self.list_raised(&b, used);
                    raise(w, &raised);
                }
                None => {
                    let v = self.read(&b, (used * size) as u64);
                    (info.download)(w, &v);
                }
            }
            self.columns.get_mut(&d).unwrap().newer = Newer::Neither;
            self.counts.downloads += 1;
        }
    }
}

/// How a function uses a value first, among the functions still to run
#[derive(Clone, Copy, PartialEq)]
enum FirstUse {
    /// The function is [clear_values](crate::clear::clear_values), which sets the value without reading it.
    Clears,
    /// The function may read the value.
    MayRead,
}

/// Changes to atoms not yet sent to the GPU
#[derive(Default)]
struct Changes {
    /// New atoms, by slot
    new: BTreeMap<usize, Entity>,
    /// Components added to atoms
    inserted: BTreeMap<TypeId, Vec<Entity>>,
    /// Slots whose presence bits changed
    touched: std::collections::BTreeSet<usize>,
}

/// Puts functions that Bevy ran in parallel into a fixed order, so that the order in which threads happened to record
/// them does not make new kernels. Functions which use the same data in a way that conflicts were already ordered by
/// Bevy, and stay in that order.
fn canonical(ops: Vec<Op>) -> Vec<Op> {
    let mut out = Vec::with_capacity(ops.len());
    let mut run: Vec<Box<Stage>> = vec![];
    let finish = |run: &mut Vec<Box<Stage>>, out: &mut Vec<Op>| {
        let n = run.len();
        if n == 0 {
            return;
        }
        let uses = |s: &Stage| -> Vec<(Key, bool)> {
            s.args
                .iter()
                .filter(|a| matches!(a.key, Key::Atom(_) | Key::Linked(_)))
                .map(|a| (a.key, a.write))
                .collect()
        };
        let used: Vec<_> = run.iter().map(|s| uses(s)).collect();
        let conflict = |i: usize, j: usize| {
            used[i]
                .iter()
                .any(|(k, w)| used[j].iter().any(|(l, x)| k == l && (*w || *x)))
        };
        // Kahn's algorithm, taking the smallest name first.
        let mut before = vec![0; n];
        let mut after: Vec<Vec<usize>> = vec![vec![]; n];
        for j in 0..n {
            for i in 0..j {
                if conflict(i, j) {
                    before[j] += 1;
                    after[i].push(j);
                }
            }
        }
        let name = |i: usize| (run[i].name, &run[i].types, run[i].stream, i);
        let mut ready: std::collections::BTreeSet<_> =
            (0..n).filter(|i| before[*i] == 0).map(name).collect();
        let mut order = vec![];
        while let Some(first) = ready.pop_first() {
            let i = first.3;
            order.push(i);
            for &j in &after[i] {
                before[j] -= 1;
                if before[j] == 0 {
                    ready.insert(name(j));
                }
            }
        }
        let mut stages: Vec<Option<Box<Stage>>> = run.drain(..).map(Some).collect();
        out.extend(
            order
                .into_iter()
                .map(|i| Op::Stage(stages[i].take().unwrap())),
        );
    };
    for op in ops {
        match op {
            Op::Stage(s) => run.push(s),
            other => {
                finish(&mut run, &mut out);
                out.push(other);
            }
        }
    }
    finish(&mut run, &mut out);
    out
}

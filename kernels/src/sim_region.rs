//! Tests of atoms against simulation volumes, which ask for atoms that leave them to be removed.

use crate::atom::Position;
use crate::clear::Clearable;
use crate::destructor::RemovalRequested;
use crate::per_atom::{gpu_component, per_atom};
#[allow(unused_imports)]
use crate::real::{self, Real, Vector3, *};
use crate::shapes::Volume;

cpu! {
    use crate::gpu_data::GpuData;
    use bevy::prelude::*;
}

cpu! {
    /// Whether atoms must stay within a [SimulationVolume], or out of it.
    #[derive(Clone, Copy)]
    pub enum VolumeType {
        /// Entities within the volume are accepted
        Inclusive,
        /// Entities outside the volume are accepted, entities within are rejected.
        Exclusive,
    }

    /// Marks an entity with a shape, such as [Sphere](crate::shapes::Sphere), as a volume that atoms are tested
    /// against.
    #[derive(Clone, Copy, Component)]
    #[component(storage = "SparseSet")]
    pub struct SimulationVolume {
        pub volume_type: VolumeType,
    }

    impl SimulationVolume {
        /// Atoms must be within this volume, or another inclusive one.
        pub fn is_inclusive(&self) -> bool {
            matches!(self.volume_type, VolumeType::Inclusive)
        }
    }

    /// Written by hand rather than by `#[gpu_component]`, which cannot store an enum. Kernels see only whether the
    /// volume is inclusive.
    impl GpuData for SimulationVolume {
        fn size() -> usize {
            4
        }
        fn put(&self, out: &mut Vec<u8>) {
            out.extend_from_slice(&(self.is_inclusive() as u32).to_le_bytes());
        }
        fn get(from: &mut &[u8]) -> Self {
            let (word, rest) = from.split_at(4);
            *from = rest;
            let volume_type = match u32::from_le_bytes(word.try_into().unwrap()) {
                0 => VolumeType::Exclusive,
                _ => VolumeType::Inclusive,
            };
            SimulationVolume { volume_type }
        }
    }
}

/// The form of [SimulationVolume] that kernels see.
#[cfg(target_arch = "spirv")]
#[repr(C)]
#[derive(Clone, Copy)]
pub struct SimulationVolume {
    /// Atoms must be within this volume, or another inclusive one.
    pub inclusive: bool,
}

#[cfg(target_arch = "spirv")]
impl SimulationVolume {
    /// Atoms must be within this volume, or another inclusive one.
    pub fn is_inclusive(&self) -> bool {
        self.inclusive
    }
}

/// How [SimulationVolume] is stored for kernels: as a `u32`, since kernels cannot store a `bool`.
#[cfg(target_arch = "spirv")]
#[doc(hidden)]
#[repr(C)]
#[derive(Clone, Copy)]
pub struct SimulationVolumeStored {
    inclusive: u32,
}

#[cfg(target_arch = "spirv")]
impl crate::per_atom::__kernel::Stored for SimulationVolume {
    type As = SimulationVolumeStored;
    #[inline]
    fn unpack(s: &Self::As) -> Self {
        SimulationVolume {
            inclusive: s.inclusive != 0,
        }
    }
}

#[cfg(target_arch = "spirv")]
impl crate::per_atom::__kernel::Pack for SimulationVolume {
    #[inline]
    fn pack(&self) -> Self::As {
        SimulationVolumeStored {
            inclusive: self.inclusive as u32,
        }
    }
}

/// Where an atom is, compared to the simulation volumes, in this step.
#[gpu_component]
#[derive(Clone, Copy, Component, Default, Clearable)]
pub struct RegionTest {
    /// Within at least one inclusive volume
    pub within_inclusive: bool,
    /// Within at least one exclusive volume
    pub within_exclusive: bool,
}

/// What the simulation volumes are, taken together.
#[gpu_component]
#[derive(Clone, Copy, Resource, Default)]
pub struct WorldSimulationVolumeState {
    /// There is at least one inclusive volume, so atoms outside all of them leave.
    pub an_inclusive_volume_exists: bool,
}

/// Tests atoms against each simulation volume of shape `T`.
#[per_atom]
pub fn perform_region_tests<T: Volume + Component>(
    #[other] volume: &T,
    #[other] kind: &SimulationVolume,
    #[other] origin: &Position,
    position: &Position,
    test: &mut RegionTest,
) {
    // Positions are fixed point on the GPU.
    #[allow(clippy::useless_conversion)]
    let (origin, position) = (Vector3::from(origin.pos), Vector3::from(position.pos));
    if volume.contains(&origin, &position) {
        match kind.is_inclusive() {
            true => test.within_inclusive = true,
            false => test.within_exclusive = true,
        }
    }
}

/// Asks for atoms to be removed if they are within an exclusive volume, or outside every inclusive one.
#[per_atom]
pub fn request_removal_outside_region(
    volumes: Res<WorldSimulationVolumeState>,
    test: &RegionTest,
    removal: &mut RemovalRequested,
) {
    if test.within_exclusive || (volumes.an_inclusive_volume_exists && !test.within_inclusive) {
        removal.0 = true;
    }
}

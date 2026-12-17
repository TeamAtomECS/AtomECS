//! Handles indexes for laser beams.
//!

use crate::per_atom::OtherIndex;
use bevy::prelude::*;

/// An index that uniquely identifies a laser entity.
/// The index value corresponds to the position of each laser in per-atom sampler arrays.
///
/// Default [LaserIndex]s are created with `initiated: false`.
/// Once the index is set, initiated is set to true.
/// This is used to detect if all lasers in the simulation are correctly indexed, in case new lasers are added.
#[derive(Clone, Copy, Default, Component)]
#[component(storage = "SparseSet")]
pub struct LaserIndex {
    pub index: usize,
    pub initiated: bool,
}
impl OtherIndex for LaserIndex {
    fn index(&self) -> usize {
        self.index
    }
}

/// Assigns a unique [LaserIndex] to each laser, in the order of their entities.
///
/// Not in the order the query visits them: [LaserIndex] is stored as a sparse set, which keeps the order its components
/// were inserted, and they are inserted by commands from several systems, which may run in any order. Each laser has
/// its own random numbers, chosen by its index, so this keeps runs with the same seed the same, on either backend.
///
/// Panics if there are more than `N` lasers.
pub fn index_lasers<const N: usize>(mut query: Query<(Entity, &mut LaserIndex)>) {
    let mut need_to_assign_indices = false;
    for (_, index) in query.iter() {
        if !index.initiated {
            need_to_assign_indices = true;
        }
    }
    if query.iter().len() > N {
        panic!(
            "There are more than {} lasers in the simulation. Increase the beam limit `N` of `LaserPlugin::<N>`, \
             and of any other plugins which use it.",
            N
        );
    }
    if need_to_assign_indices {
        let mut lasers: Vec<_> = query.iter_mut().collect();
        lasers.sort_by_key(|(entity, _)| *entity);
        for (laser_index, (_, mut index)) in lasers.into_iter().enumerate() {
            index.index = laser_index;
            index.initiated = true;
        }
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;

    #[test]
    fn test_index_lasers() {
        let mut app = App::new();

        let test_entity_1 = app.world_mut().spawn(LaserIndex::default()).id();
        let test_entity_2 = app.world_mut().spawn(LaserIndex::default()).id();

        app.add_systems(Update, index_lasers::<4>);
        app.update();

        let index_1 = app
            .world()
            .entity(test_entity_1)
            .get::<LaserIndex>()
            .expect("entity not found");
        let index_2 = app
            .world()
            .entity(test_entity_2)
            .get::<LaserIndex>()
            .expect("entity not found");
        assert_ne!(index_1.index, index_2.index);
    }
}

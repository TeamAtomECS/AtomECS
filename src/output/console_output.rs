//! Writes diagnostic output to the console window.

use crate::atom::*;
use crate::integrator::{Step};
use bevy::prelude::*;

/// Steps between outputs of [console_output]
pub const STEPS_BETWEEN_CONSOLE_OUTPUTS: u64 = 100;

/// A system that writes diagnostic output to the console window, every [STEPS_BETWEEN_CONSOLE_OUTPUTS] steps.
///
/// Add it to [SimulationSet::Output](crate::schedule::SimulationSet::Output), with the run condition
/// [console_output_is_due]. On the GPU, it counts atoms, so the CPU waits for the GPU before it runs: the run condition
/// makes it wait only in the steps that output.
pub fn console_output(
    step: Res<Step>,
    query: Query<&Atom>
) {
    if step.n % STEPS_BETWEEN_CONSOLE_OUTPUTS == 0 {
        let atom_number = query.iter().count();
        println!("Step {}: simulating {} atoms.", step.n, atom_number);
    }
}

/// True in the steps in which [console_output] writes
pub fn console_output_is_due(step: Res<Step>) -> bool {
    step.n % STEPS_BETWEEN_CONSOLE_OUTPUTS == 0
}

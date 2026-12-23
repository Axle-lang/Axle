//! The machine clone: a second body, cut as a state machine, for each plain
//! function a `spawn` runs whose frame form is `Machine`.
//!
//! Pipeline role: the first stage of the program run, before any transform or
//! check, and only when code is emitted. The clone is an `async fn` the
//! compiler wrote, so every later pass reads it as one: drop insertion, the
//! async checks and `async_lowering` see it as they see a source `async fn`.
//!
//! The natural body is untouched, and a caller on a stack keeps calling it. A
//! `spawn` of the function is retargeted to the clone, and inside a clone each
//! call [`CallWait`](axle_sema_facts::call::suspending::CallWait) reads as
//! awaitable becomes an `await` — of the callee's own clone, or of the parking
//! native's twin. The frame form reads the same classification, so a body it
//! calls a machine is one this pass knows how to cut.
//!
//! Entry: the built HIR. Exit: the clones appended to the function table and
//! every eligible `spawn` naming one; no other node changed.

mod cut;
mod plan;
mod retarget;
#[cfg(test)]
mod tests;
mod waiting_teardowns;

use axle_hir::program::HirProgram;

use axle_sema_facts::call::from_hir::TraitPolicy;
use axle_sema_facts::call::suspending;
use axle_sema_facts::call::trait_rows::TraitRows;

use cut::Cutter;
use plan::ClonePlan;

/// Cut the clones the program's spawns can run, and point those spawns at
/// them.
///
/// A suspension fact that cannot be built cuts nothing: every spawn keeps its
/// stack, which costs memory and never a miscompile.
pub(crate) fn run(program: &mut HirProgram) {
    let rows = TraitRows::of(program);
    let traits = TraitPolicy::Expand(&rows);
    let Ok(frames) = suspending::derive(program, traits) else {
        return;
    };
    let Ok(plan) = ClonePlan::of(program, &frames, traits) else {
        return;
    };
    if plan.is_empty() {
        return;
    }
    let mut ids = program.take_node_id_allocator();
    let cutter = Cutter {
        plan: &plan,
        program,
        frames: &frames,
        traits,
    };
    let clones: Option<Vec<_>> = plan
        .pairs()
        .map(|(natural, clone)| {
            let natural = program.try_function(natural)?;
            Some((clone, cutter.clone_of(natural, &mut ids)))
        })
        .collect();
    program.restore_node_id_allocator(ids);
    let Some(clones) = clones else {
        return;
    };
    for (planned, clone) in clones {
        let minted = program.push_function(clone);
        debug_assert_eq!(minted, planned, "a clone takes the id its plan counted on");
    }
    retarget::spawns(program, &plan);
}

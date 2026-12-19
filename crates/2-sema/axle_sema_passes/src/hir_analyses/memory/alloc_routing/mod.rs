//! Walk the HIR and stamp [`HirAllocStrategy`] on every allocation
//! site. The decision lives entirely in sema so codegen becomes a
//! transcripteur — for each `HeapAlloc` / `SharedAlloc` /
//! `ArenaAlloc` / `NewArray` / `ArrayRepeat` site it reads the
//! strategy and dispatches to the matching emission path.
//!
//! Pre-condition : `transforms::unzeroed_alloc` has already flipped
//! `ArrayRepeat.fill_elision` where applicable so the classifier sees
//! the final shape.
//!
//! Post-condition : every reachable allocation site has a non-default
//! `strategy` (and, for `NewArray`, a seeded sign guard in `count_proof`).

mod fill_tier;
#[cfg(test)]
mod frontend_tests;
mod journal;
mod release_plan;
mod router;
mod strategy;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod twisted_tests;

pub(crate) use release_plan::{
    array_buffer_strategy, array_repeat_freed_when_uninit, classify_array_buffer_init,
    classify_constant_libc_buffer, reclaimed_with_frame, ArrayBufferDrop,
};
pub(crate) use router::run;

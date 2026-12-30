//! The accessor-shape stamp — the single place a container's `get` / `set` /
//! `size` is *recognised*.
//!
//! Three consumers ask the same question of every body in the program: is this a
//! bounded read, a bounded write, a length accessor? Answered at each of them
//! that is three whole-program walks, two of which recompute the same fault
//! summaries to do it. This pass asks once and stamps the answer on
//! [`axle_hir::program::HirFunction`], so a reader consumes a fact about *what the
//! function is* instead of re-deriving it from what its statements look like.
//!
//! **Nothing here decides anything about a call site.** The stamp says only that
//! a function has a shape; whether a particular call's fault is dischargeable is
//! the relational proof's business, and every gate that keeps a checked call
//! (element ownership, index width, full discharge of `0 <= i < recv.<F>`) still
//! runs at the consumer. A wrongly-stamped shape would elide a real bounds
//! check, so each recogniser refuses whatever it cannot fully account for.
//!
//! **Entry**: a lowered `HirProgram`, bodies final. **Exit**: every function that
//! has one of the three shapes carries it in `accessor`, and
//! `analyses_run.accessor_shape` is set. The payloads are clones of body
//! subtrees, so this must run immediately before its consumer — a pass that
//! rewrote a body in between would leave them stale.

use std::collections::HashMap;

use axle_hir_core::ids::{FunctionId, ParamId};

use axle_hir::program::{HirAccessor, HirFunction, HirProgram};

use crate::hir_analyses::relational::fault::fault_lower::{
    length_return, non_fault_return, oob_guard_shape, single_index_store,
};
use crate::hir_analyses::relational::fault::fault_summary::{fault_summaries, FaultSummary};

/// Recognise every accessor shape in `program` and stamp it on its function.
pub(crate) fn stamp(program: &mut HirProgram) {
    let summaries = fault_summaries(program);
    // Every user function is restamped, a shape-less one with `None`: a body a
    // later rewrite changed must not keep the shape it had.
    let stamps: Vec<(usize, Option<HirAccessor>)> = program
        .iter_user_functions()
        .map(|f| (f.id.index(), shape_of(f, &summaries)))
        .collect();
    for (index, accessor) in stamps {
        if let Some(f) = program.functions.get_mut(index) {
            f.set_accessor(accessor);
        }
    }
    program.mark_analysis_ran(|ran| &mut ran.accessor_shape);
}

/// The one shape `f` has, if any.
///
/// The three are mutually exclusive by construction: a length accessor's whole
/// body is exactly `return self.<F>` (nothing else, see `length_return`), while
/// both bounded shapes open with a fault guard and their tails are an index read
/// or an index store — never a bare field.
fn shape_of(f: &HirFunction, summaries: &HashMap<FunctionId, FaultSummary>) -> Option<HirAccessor> {
    // Every shape below reads `self.<F>`, so it needs a receiver — a `static fn`
    // whose first parameter is an ordinary object must not be mistaken for one.
    // The `Option` is carried down rather than unwrapped: every recogniser reads
    // `self` through `is_self`, so a receiver-less body matches no shape.
    let recv = f.receiver_param();
    f.kind.class()?;
    if let Some(field) = length_return(&f.body, recv) {
        return Some(HirAccessor::Length { field });
    }
    let summary = summaries.get(&f.id)?;
    if let Some(guard) = summary
        .null_guard
        .as_ref()
        .and_then(|g| oob_guard_shape(g, recv))
    {
        if let Some(happy_path) = non_fault_return(&f.body) {
            return Some(HirAccessor::BoundedRead {
                index_param: guard.index_param,
                bound_field: guard.bound_field,
                happy_path: Box::new(happy_path),
            });
        }
    }
    // A write reports its fault by throwing or stays silent (`return false`). The
    // silent form is safe to stamp: the consumer retargets only a call whose
    // result is discarded, so the constant the guard arm returned is never read.
    let write_guard = summary
        .throw_guard
        .as_ref()
        .or(summary.silent_guard.as_ref());
    if let Some(guard) = write_guard.and_then(|g| oob_guard_shape(g, recv)) {
        if let Some((store, value_param)) = single_index_store(&f.body, recv) {
            // The index and the value must be distinct parameters — the store
            // writes a by-parameter value at a by-parameter index.
            if value_param != guard.index_position() {
                return Some(HirAccessor::BoundedWrite {
                    index_param: guard.index_param,
                    value_param: ParamId::new(value_param as u32),
                    bound_field: guard.bound_field,
                    store: Box::new(store),
                });
            }
        }
    }
    None
}

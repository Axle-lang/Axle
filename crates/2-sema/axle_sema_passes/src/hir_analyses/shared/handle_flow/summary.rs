//! Which parameters a function drains on every normal return.
//!
//! `fn eat(f : Future<i32>) : i32 { return await f; }` consumes the handle it
//! is handed, so `eat(f); await f;` is a second consumption the caller's walk
//! can see — provided it knows what `eat` does. Each summary is read off the
//! callee's own body by the same walk, with no summaries of its own: one
//! level deep, so a function that only hands its parameter on to another is
//! not summarised, and a missed consumption is the cost, never a false one.
//!
//! A machine is not summarised: calling it builds the machine, and its
//! body drains the parameter only when the machine is driven, at a point the
//! caller's walk does not place.

use std::collections::HashMap;

use axle_hir_core::ids::FunctionId;

use axle_hir::expr::Binding;
use axle_hir::program::HirProgram;

use super::handles::Handles;
use super::walk::DoubleConsume;

/// The parameter positions each summarised function drains.
pub(crate) type ParamSummaries = HashMap<FunctionId, Vec<usize>>;

pub(super) fn param_consumption(program: &HirProgram) -> ParamSummaries {
    let none = ParamSummaries::new();
    program
        .iter_user_functions()
        .filter(|f| !f.is_machine())
        .filter_map(|f| {
            let handles = Handles::of(f);
            let tracked: Vec<(usize, Binding)> = f
                .params
                .iter()
                .enumerate()
                .map(|(position, p)| (position, Binding::Param(p.id)))
                .filter(|(_, b)| handles.tracks(*b))
                .collect();
            if tracked.is_empty() {
                return None;
            }
            let outcome = DoubleConsume::new(&handles, &none).run(&f.body);
            let exits = outcome.exits?;
            // A parameter written a new value drains that value, not the
            // caller's handle.
            let drained: Vec<usize> = tracked
                .iter()
                .filter(|(_, b)| !outcome.rebound.contains(b) && exits.has_drained(*b))
                .map(|(position, _)| *position)
                .collect();
            (!drained.is_empty()).then_some((f.id, drained))
        })
        .collect()
}

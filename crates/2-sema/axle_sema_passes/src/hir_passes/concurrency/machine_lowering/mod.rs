//! Machine lowering — rewrite every machine into a coroutine state
//! machine, and every call to one into a [`HirExprKind::CoroCreate`].
//!
//! Pipeline role: a dedicated stage between `run_blocking_checks` and
//! `run_post_check` (skipped on the LSP path, and whenever blocking
//! checks errored).
//!
//! Entry invariant: every check saw the natural body — in particular
//! `drop_insertion` already materialised the cleanup statements (their
//! `HirExpr` operands travel through the frame rewrite verbatim), and only a
//! body whose frame form is a machine is marked for this pass: one that waits
//! in a protected scope keeps a stack.
//!
//! Exit invariant: a machine's sole parameter is its heap frame, its body is
//! the `while(true)` dispatch machine, `effective_return_type` is `I64` (the
//! resume ABI), `machine` carries the frame `TypeId`, no claim about the
//! declared return survives on `returns_fresh_alloc`, and no plain `Call` to a
//! machine remains anywhere in the program — in a body or in the
//! unwind-cleanup list a raising node replays. A `spawn` of a machine that can
//! run without a stack says so ([`launch_backing`]). A trait contract cannot be
//! machine, so a machine implementation of a trait method is refused by trait
//! conformance before this pass runs.
//!
//! The pass leans on three precedents: `self_tail_call` (structural
//! body rewrite + id minting), `synth_destructors` (post-freeze type
//! synthesis), and the spawn thunk's i64 widen conventions (read by
//! codegen off `machine_frame()` / `effective_return_type`).
mod call_sites;
mod departure_hoist;
mod extract;
mod flag_classes;
mod frame;
mod frame_release;
mod launch_backing;
mod machine;
mod normalize;
mod operand_order;
mod rebound_strings;
mod release_nulling;
mod rewrite;
mod segments;
#[cfg(test)]
mod test_hir;
#[cfg(test)]
mod test_programs;
#[cfg(test)]
mod tests;
mod waiting_loops;

use std::collections::HashMap;

use axle_diagnostics::{Span, SyntheticReason};
use axle_hir_core::verdict::MachineForm;

use axle_hir::program::HirProgram;

use crate::error::SemanticError;

use call_sites::{CallSites, MachineFrames};
use launch_backing::StacklessMachines;

/// The pass a drift diagnostic names.
const PASS_NAME: &str = "machine_lowering";

/// Run the transform over the whole program.
///
/// A frame-synthesis drift (a "should be unreachable" invariant break in
/// the segmenter / frame builder) pushes a typed E0001 diagnostic into
/// `errors` rather than aborting, so the pass is infallible for the
/// pipeline: on drift the program is rejected before codegen, on the
/// happy path `errors` is untouched and the produced HIR is unchanged.
pub(crate) fn run(program: &mut HirProgram, errors: &mut Vec<SemanticError>) {
    let targets: Vec<usize> = program
        .functions
        .iter()
        .enumerate()
        .filter(|(_, f)| f.machine == MachineForm::Unlowered && !f.is_native)
        .map(|(i, _)| i)
        .collect();
    let Some(&first) = targets.first() else {
        return;
    };
    let mut ids = program.take_node_id_allocator();
    let mut frames = MachineFrames::default();
    let mut waits = HashMap::new();
    for idx in targets {
        let lowered = machine::lower_one(program, idx, &mut ids, errors);
        let resume = program.functions[idx].id;
        frames.by_function.insert(resume, lowered.frame);
        waits.insert(resume, lowered.waits);
    }
    // Asked while a call to a machine still names it: the graph reads no
    // edge off a `CoroCreate`.
    let stackless = StacklessMachines::among(program, &waits);
    if let Err(e) = &stackless {
        let span = synth(program.functions[first].span);
        errors.push(SemanticError::lowering_invariant_broken(
            PASS_NAME,
            &e.to_string(),
            span,
        ));
    }
    let method_frames = frames.by_method_slot(program);
    // The machines just built are rewritten too: a machine awaiting another
    // calls it like any body does.
    let mut cs = CallSites {
        frames: &frames.by_function,
        method_frames: &method_frames,
    };
    for f in program.functions.iter_mut() {
        cs.rewrite_block(&mut f.body);
    }
    if let Ok(stackless) = stackless {
        stackless.stamp_launches(program);
    }
    program.restore_node_id_allocator(ids);
}

/// Synthesised-node span: inherits the rewritten source position,
/// tagged as machine lowering.
fn synth(from: Span) -> Span {
    Span::inherited_from(from, SyntheticReason::MachineLowering)
}

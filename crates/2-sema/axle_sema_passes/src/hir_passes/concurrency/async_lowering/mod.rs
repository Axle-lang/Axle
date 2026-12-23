//! Async lowering — rewrite every `async fn` into a coroutine state
//! machine, and every call to one into a [`HirExprKind::CoroCreate`].
//!
//! Pipeline role: a dedicated stage between `run_blocking_checks` and
//! `run_post_check` (skipped on the LSP path, and whenever blocking
//! checks errored).
//!
//! Entry invariant: every check saw the natural body — in particular
//! `drop_insertion` already materialised the cleanup statements (their
//! `HirExpr` operands travel through the frame rewrite verbatim), and
//! `async_check` rejected the shapes the flat machine cannot express (awaits in
//! loops / protected blocks, arena use, async main).
//!
//! Exit invariant: an async fn's sole parameter is its heap frame, its body is
//! the `while(true)` dispatch machine, `effective_return_type` is `I64` (the
//! resume ABI), `async_frame` carries the frame `TypeId`, no claim about the
//! declared return survives on `returns_fresh_alloc`, and no plain `Call` to an
//! async fn remains anywhere in the program — in a body or in the
//! unwind-cleanup list a raising node replays. A `spawn` of a machine that can
//! run without a stack says so ([`launch_backing`]). A trait contract cannot be
//! `async`, so an `async` implementation of a trait method is refused by trait
//! conformance before this pass runs.
//!
//! The pass leans on three precedents: `self_tail_call` (structural
//! body rewrite + id minting), `synth_destructors` (post-freeze type
//! synthesis), and the spawn thunk's i64 widen conventions (read by
//! codegen off `async_frame` / `effective_return_type`).
mod call_sites;
mod departure_hoist;
mod extract;
mod flag_classes;
mod frame;
mod frame_release;
mod launch_backing;
mod machine;
mod normalize;
mod release_nulling;
mod rewrite;
mod segments;
#[cfg(test)]
mod tests;

use std::collections::HashMap;

use axle_diagnostics::{Span, SyntheticReason};

use axle_hir::program::HirProgram;

use crate::error::SemanticError;

use call_sites::{AsyncFrames, CallSites};
use launch_backing::StacklessMachines;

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
        .filter(|(_, f)| f.is_async && !f.is_native && f.async_frame.is_none())
        .map(|(i, _)| i)
        .collect();
    if targets.is_empty() {
        return;
    }
    let mut ids = program.take_node_id_allocator();
    let mut frames = AsyncFrames::default();
    let mut waits = HashMap::new();
    for idx in targets {
        let lowered = machine::lower_one(program, idx, &mut ids, errors);
        let resume = program.functions[idx].id;
        frames.by_function.insert(resume, lowered.frame);
        waits.insert(resume, lowered.waits);
    }
    // Asked while a call to an async fn still names it: the graph reads no
    // edge off a `CoroCreate`.
    let stackless = StacklessMachines::among(program, &waits);
    let method_frames = frames.by_method_slot(program);
    // The machines just built are rewritten too: an async fn awaiting another
    // calls it like any body does.
    let mut cs = CallSites {
        frames: &frames.by_function,
        method_frames: &method_frames,
    };
    for f in program.functions.iter_mut() {
        cs.rewrite_block(&mut f.body);
    }
    stackless.stamp_launches(program);
    program.restore_node_id_allocator(ids);
}

/// Synthesised-node span: inherits the rewritten source position,
/// tagged as async lowering.
fn synth(from: Span) -> Span {
    Span::inherited_from(from, SyntheticReason::AsyncLowering)
}

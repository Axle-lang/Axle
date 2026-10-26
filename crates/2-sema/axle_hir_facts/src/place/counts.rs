//! The buffer counts a body may be trusted with — the projection of
//! `HirLocal::static_buf_count` over the bindings nothing re-binds.
//!
//! `static_buf_count` is stamped by `hir_builder::stmt::var_decl` from the
//! **declaring** initialiser and cleared by exactly one thing,
//! `hir_analyses::buf_count`. That pass is an *analysis*, and every transform
//! runs before every analysis, so a transform reading the field raw takes the
//! count of the first buffer a local ever held:
//!
//! ```text
//! let a : i32[] = malloc<i32>(64);   // static_buf_count = Some(64)
//! a = malloc<i32>(4);                // still Some(64)
//! ```
//!
//! The stale value is wrong in the one direction that matters: it is *larger*
//! than the length the local now has, so a range proven "within the buffer" by
//! it is not, and the guard-free rewrite that rests on the proof — a
//! `@llvm.memset` for the array idioms, a bounds precheck the vector loop
//! omits — runs past the end.
//!
//! Entry: a function body and its locals, before the analysis that clears the
//! field. Exit: the counts of the locals [`axle_hir::collect_binding_writes`]
//! does not report, so every count returned names a buffer that binding still
//! holds.
//!
//! # Which way it errs
//!
//! Dropping a count that was in fact stable costs a compile-time length: the
//! consumer falls back to the runtime header it would have used anyway, or
//! leaves the loop scalar. Keeping a stale one un-guards a real overrun. Every
//! write form therefore counts, through the same scan — so a pass that reads
//! this map cannot disagree with the repair that clears the field.

use std::collections::HashMap;

use axle_hir::{collect_binding_writes, HirBlock, HirLocal, LocalId};

/// The `LocalId → element count` map a pre-analysis pass may prove ranges with.
///
/// Only locals with a constant count (a `T[N]` / `malloc<T>(N)` binding) whose
/// binding the body never re-binds appear; every other buffer is absent, and
/// absent is what a consumer must read as "no length proven here".
pub fn trusted_buf_counts(body: &HirBlock, locals: &[HirLocal]) -> HashMap<LocalId, u64> {
    if locals.iter().all(|l| l.static_buf_count.is_none()) {
        return HashMap::new();
    }
    let written = collect_binding_writes(body).locals;
    locals
        .iter()
        .filter(|l| !written.contains(&l.id))
        .filter_map(|l| l.static_buf_count.map(|count| (l.id, count)))
        .collect()
}

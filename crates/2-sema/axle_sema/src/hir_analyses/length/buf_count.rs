//! Repair `HirLocal::static_buf_count` — drop it on any local the body re-binds.
//!
//! # Why it exists
//!
//! `static_buf_count` is the element count of a buffer, stamped by
//! `hir_builder::stmt::var_decl` from the **declaring initialiser**
//! (`T[N]` / `T[N](v)` / `malloc<T>(N)` with a constant `N`). Nothing else
//! writes it, and this pass is the only thing that clears it. Without that, a
//! local re-bound to a different buffer keeps the *first* buffer's count:
//!
//! ```text
//! let a : i32[] = malloc<i32>(64);   // static_buf_count = Some(64)
//! a = malloc<i32>(4);                // still Some(64)
//! ```
//!
//! Four consumers read that count as a length, and the stale value is wrong in
//! the one direction that matters. `range` proves an index in range against it,
//! `bounds_dom` treats a guard as covering, `len_source` folds it into the
//! access's `HirLenSource`, and codegen builds a typed `[N x elem]` `inbounds`
//! GEP from it. Shrink the buffer and the count is *larger* than the real
//! length — so every one of those turns into an unguarded access past the end,
//! and the GEP's `inbounds` makes it UB rather than a trap.
//!
//! The field is repaired here, once, rather than gated at each consumer, so a
//! reader added from here on inherits the repair rather than the hazard. The
//! line runs the other way for a pass that reads the field *earlier*: the
//! transforms run before every analysis, so one that proves a range with this
//! count cannot wait for the repair and must take the same scan itself —
//! [`axle_hir_facts::place::counts::trusted_buf_counts`] is that scan, and
//! `hir_passes::{auto_vectorize, array_idioms}` both read it.
//!
//! # Which way it errs
//!
//! Dropping a count that was in fact stable costs a compile-time length —
//! the access falls back to the header load it would have used anyway, and the
//! GEP to the flat shape. Keeping a stale one un-guards a real overrun. Every
//! write form therefore counts, via the shared [`axle_hir::collect_binding_writes`]
//! scan, whose "which expressions write" answer is
//! [`axle_hir::HirExprKind::write`]'s exhaustive match, so a new place kind
//! breaks that build rather than reading here as "not a write".
//!
//! Entry: bodies are final for the analyses (`hir_analyses::schedule`). Exit: a
//! `static_buf_count` surviving to an **analysis** names a single-assignment
//! binding.

use axle_hir::{collect_binding_writes, HirProgram};

/// Drop `static_buf_count` on every local its function re-binds.
pub(crate) fn run(program: &mut HirProgram) {
    for f in program.iter_user_functions_mut() {
        if f.locals.iter().all(|l| l.static_buf_count.is_none()) {
            continue;
        }
        let written = collect_binding_writes(&f.body).locals;
        for l in f.locals.iter_mut() {
            if written.contains(&l.id) {
                l.clear_static_buf_count();
            }
        }
    }
}

#[cfg(test)]
mod tests;

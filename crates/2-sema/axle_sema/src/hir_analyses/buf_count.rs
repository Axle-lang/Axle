//! Repair `HirLocal::static_buf_count` — drop it on any local the body re-binds.
//!
//! # Why it exists
//!
//! `static_buf_count` is the element count of a buffer, stamped by
//! `hir_builder::stmt::var_decl` from the **declaring initialiser**
//! (`T[N]` / `T[N](v)` / `malloc<T>(N)` with a constant `N`). Nothing else ever
//! writes it, and — until this pass — nothing ever cleared it. A local re-bound
//! to a different buffer therefore kept the *first* buffer's count:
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
//! The field is repaired here, once, rather than gated at each consumer: a
//! fifth reader would otherwise inherit the hazard by default, which is how
//! this one reached four.
//!
//! # Direction of conservatism
//!
//! Dropping a count that was in fact stable costs a compile-time length —
//! the access falls back to the header load it would have used anyway, and the
//! GEP to the flat shape. Keeping a stale one un-guards a real overrun. Every
//! write form therefore counts, via the shared
//! [`crate::hir_shared::local_writes::written_locals`] scan, whose `HirLValue`
//! match is exhaustive so a new place kind breaks this build.
//!
//! Entry: bodies are final (this runs before every consumer — see
//! `hir_analyses::schedule`). Exit: a surviving `static_buf_count` names a
//! single-assignment binding.

use crate::hir_shared::local_writes::written_locals;
use axle_hir::HirProgram;

/// Drop `static_buf_count` on every local its function re-binds.
pub(crate) fn run(program: &mut HirProgram) {
    for f in program.iter_user_functions_mut() {
        if f.locals.iter().all(|l| l.static_buf_count.is_none()) {
            continue;
        }
        let written = written_locals(&f.body);
        for l in f.locals.iter_mut() {
            if written.contains(&l.id.0) {
                l.static_buf_count = None;
            }
        }
    }
}

#[cfg(test)]
mod tests;

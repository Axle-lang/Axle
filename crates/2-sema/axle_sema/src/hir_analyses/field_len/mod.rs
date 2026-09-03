//! Class-field element counts — turn a field-rooted receiver's
//! [`HirLenSource::Header`] into the constant the field's allocator gives it.
//!
//! # Pipeline role
//!
//! `hir_analyses::len_source` completes the length stamp for a receiver rooted
//! at a **local**: a `let buf = malloc<T>(N)` binding carries `N` on
//! `HirLocal::static_buf_count`, and the access reads `Const(N)` instead of the
//! header. A receiver rooted at a **field** has no such binding, so
//! `self.rows[i]` reaches codegen as `Header` and every guard pays a header GEP
//! plus a load — and every elision pass that needs a number to compare against
//! declines with `Blocker::NoRecognisedLengthAccessor`.
//!
//! This pass supplies that number for the one shape where it is a property of
//! the *class* rather than of an instance: a field whose every assignment in the
//! whole program allocates the same compile-time count. Its length is then that
//! count for every instance that will ever exist, so the stamp is a class-wide
//! fact and needs no reasoning about which object a receiver denotes.
//!
//! # The premise, and the direction it fails in
//!
//! The claim stamped is: *every buffer this field can hold has exactly `n`
//! elements*. It rests on three things, one per module below, and the
//! disqualifier for each is fail-closed — an unrecognised shape drops the
//! candidate rather than keeping it.
//!
//!  1. **Every write is seen** — [`scan`]. A claim about the program the
//!     scan walks: whole for a user build, one module wide for a stdlib
//!     build, which is why [`candidates`] keys only private fields there.
//!  2. **Every write's count is the same constant** — [`count`].
//!  3. **The field's key names one field** — [`candidates`].
//!
//! Which way it fails: a missed write leaves a *stale, larger* count and
//! un-guards an overrun, so every unrecognised shape must disqualify rather
//! than be ignored. Nothing here ever widens an existing stamp — only
//! `Header` is rewritten, and only to `Const`.
//!
//! # Entry / exit invariants
//!
//! Entry: `len_source` has run, so a field-rooted dynamic-array access already
//! carries `Header`. Exit: such an access carries `Const(n)` when its field
//! qualifies, and is untouched otherwise. Codegen then compares against a
//! constant and addresses through the typed `[n x T]` GEP; the elision passes
//! that follow (`range`, `bounds_dom`) get a length they can name.
//!
//! `HirExprKind::ArrayLen` is deliberately not rewritten, mirroring
//! `len_source`: that node keeps the stamp lowering gave it from the receiver
//! *type*, and a header read of a field this pass qualified returns the very
//! same count.

mod candidates;
mod count;
mod scan;
mod stamp;

use axle_hir::visitor::HirVisitMut;
use axle_hir::{HirProgram, TypeId};

/// A class field, keyed the way both a read (`HirFieldExpr`) and a write
/// (`HirLValue::Field`) spell it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(super) struct FieldKey {
    origin: TypeId,
    index: u32,
}

/// Entry point — rewrite `Header` to `Const(n)` on every access rooted at a
/// field whose element count is a whole-program constant.
///
/// The stamp walks the user functions and not the lambdas: a `self.rows[i]`
/// inside a lambda keeps `Header`. Fewer stamps, never more — the scan still
/// reads the lambdas' writes, so the fold is only forfeited there, not made
/// unsound.
pub(crate) fn run(program: &mut HirProgram) {
    let lens = scan::qualified_fields(program);
    if lens.is_empty() {
        return;
    }
    for f in program.iter_user_functions_mut() {
        stamp::Stamp::new(&lens).visit_block(&mut f.body);
    }
}

#[cfg(test)]
mod tests;

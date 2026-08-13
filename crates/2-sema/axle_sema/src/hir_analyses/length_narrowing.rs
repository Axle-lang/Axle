//! The narrowing witness a container's own size accessor carries.
//!
//! # The fact, and why no interval can supply it
//!
//! `ArrayList.size()` is `return self.len as i32;`. That truncation is the one
//! every container size crosses on its way to a caller, and it is the one whose
//! `sext (trunc x)` round trip keeps an index signed — with it flagged, the
//! `srem` behind `i % list.size()` becomes a `urem` and its division guard goes.
//!
//! [`crate::hir_analyses::range`] cannot witness it. The interval domain routes a
//! *field read* to ⊤ (`descend_opaque`), so `self.len` has no bound and never
//! will: no amount of loop widening reaches a value that lives in memory.
//!
//! The bound is a **width**, not a value. A container that hands its size back as
//! `i32` cannot be holding more than `i32::MAX` elements without its own accessor
//! lying about its own field, so the narrowing to that width keeps the value.
//! That claim is exactly what [`axle_hir::HirAccessor::Length`] plus the declared
//! return type already state — `relational::fault_lower` derives its own `len_bits`
//! from the same pair.
//!
//! # Placement, which two constraints fix exactly
//!
//! - **After `accessor_shape`**: before it, every `HirFunction::accessor` is
//!   `None`, so a reader placed earlier sees nothing. It cannot be moved up — it
//!   `requires` `relational`, and it must stay next to its consumer because its
//!   stamp holds clones of body subtrees.
//! - **After `nonneg_params`**: that pass re-interprets bodies through
//!   `range::interpret_with_param_seeds`, and `range::carry::narrowing_fit` writes
//!   on every round *including the negative answer*. A witness stamped before it
//!   would be silently cleared on a final binary.
//!
//! # Which way the error runs
//!
//! Asymmetric, like every consumer of this field: a missing witness costs the
//! fold, a wrong one is undefined behaviour — LLVM takes `nsw` as a promise and
//! poisons the value. So this pass only ever writes the positive answer, on a
//! function whose accessor stamp and declared width both hold; it never clears a
//! witness someone else proved.

use axle_hir::{
    CastKind, HirAccessor, HirCastExpr, HirExpr, HirExprKind, HirProgram, HirStmtKind,
    NarrowingFit, PassId, Reason, Stamped,
};

use crate::hir_analyses::range::tyrange::int_type_range;

/// Stamp [`axle_hir::HirCastExpr::narrowing_fit`] on every length accessor's own
/// return truncation.
pub(crate) fn run(program: &mut HirProgram) {
    // The accessor stamp is this pass's whole premise; without it every function
    // reads as "not an accessor" and the pass would be a silent no-op.
    if !program.analyses_run.accessor_shape {
        return;
    }
    for f in program.functions.iter_mut() {
        if !matches!(f.accessor, Some(HirAccessor::Length { .. })) {
            continue;
        }
        let Some(target) = int_type_range(&f.return_type) else {
            continue;
        };
        let Some(cast) = sole_return_cast(f) else {
            continue;
        };
        // The narrowing must land on the width the accessor declares: that is the
        // width the container committed to, and the only one its invariant covers.
        if cast.kind == CastKind::IntTruncation && int_type_range(&cast.to) == Some(target) {
            cast.narrowing_fit = Stamped::new(
                NarrowingFit::SignedValue,
                PassId::LengthNarrowing,
                Reason::ContainerWidthBound,
            );
        }
    }
}

/// The cast a body returns, when the body is exactly one return of one cast.
///
/// Both shapes are reached because both exist at this point in the schedule: an
/// explicit `return e;` lowers to a `Return` statement, and `tail_expr` — which
/// would move it into `body.result` — runs earlier than this pass for some bodies
/// and not others. Answering for only one of them would make the witness depend
/// on how the accessor was written.
fn sole_return_cast(f: &mut axle_hir::HirFunction) -> Option<&mut HirCastExpr> {
    let returned: &mut HirExpr = match f.body.result.as_mut() {
        Some(tail) => tail,
        None => match f.body.stmts.last_mut()?.kind {
            HirStmtKind::Return(Some(ref mut e)) => e,
            _ => return None,
        },
    };
    match returned.kind {
        HirExprKind::Cast(ref mut c) => Some(c),
        _ => None,
    }
}

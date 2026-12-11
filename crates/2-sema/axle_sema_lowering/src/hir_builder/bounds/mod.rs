//! Compile-time bounds inference for array index access.
//!
//! "Bounds" here means **integer-interval** bounds (`[lo, hi[` value
//! ranges) for bounds-check elision — NOT generic **trait bounds**
//! (`K: Hashable`), which are a wholly distinct concept resolved in
//! `stdlib_class::instantiate::bounds` (E0601).
//!
//! Layout:
//! - [`scope`] — the flow-sensitive state: [`IntRange`] per local plus the
//!   symbolic [`PlaceKey`] length bounds ([`BoundsScope`]).
//! - [`infer`] — range inference over an `HirExpr`.
//! - [`propagate`] — constraint propagation from `if` / loop conditions.
//! - this module — [`check_index_access`], the single point that reads the
//!   scope and finalises each index's [`axle_hir_core::verdict::BoundsCheckPolicy`].
//!
//! Consumed by [`crate::hir_builder::expr::collections::index_access`] and
//! `expr::lvalue::convert` for the `arr[idx]` proof, and seeded by
//! [`crate::hir_builder::stmt::loops`] (`for-of` induction) and the `if` /
//! `while` guard propagation.

pub mod infer;
pub mod propagate;
pub mod scope;

pub(crate) use scope::{place_key_of, BoundsScope, IntRange, PlaceKey};

use axle_diagnostics::Span;
use axle_hir_core::stamp::{PassId, Reason, Stamped};
use axle_hir_core::ty::{ArraySize, HirType};
use axle_hir_core::verdict::{BoundsCheckPolicy, HirLenSource};

use axle_hir::expr::HirExpr;

use axle_sema_kernel::bounds::{window_standing, WindowStanding};

use crate::error::SemanticError;

/// The two facts an index access carries away from lowering: whether its
/// runtime guard is needed, and where the length that guard compares against
/// lives. They are decided by the same receiver match and travel together to
/// the same node, so they are returned together (CONV-014).
#[derive(Debug, Clone, Copy)]
pub(crate) struct IndexAccessFacts {
    pub(crate) check: Stamped<BoundsCheckPolicy>,
    pub(crate) len_source: HirLenSource,
}

/// Where a receiver of this type keeps its element count.
///
/// The single classification behind every `HirLenSource` stamp — the indexed
/// access ([`check_index_access`]) and the `arr.length` read both call it, so a
/// program cannot end up guarding an access against one length while reading a
/// different one for the same buffer.
///
/// It is only meaningful **at lowering**: afterwards the same buffer's type
/// reads `HeapOwned(elem)`, with no `Array` marker to tell a static array from a
/// dynamic one — or from an owned object. That is the whole reason the answer is
/// stamped rather than asked again later.
///
/// Enumerated (no `_`): a receiver type that carries a length would otherwise
/// inherit `Unknown` silently, and `Unknown` is not a neutral answer — it is
/// the value `loop_bounds_hoist` refuses a candidate on and the one codegen has
/// no length to read for. A new `HirType` must be classified here.
pub(crate) fn len_source_of(ty: &HirType) -> HirLenSource {
    match ty {
        HirType::Array {
            size: ArraySize::Static(n),
            elem: _,
        } => HirLenSource::Const(*n),
        HirType::Array {
            size: ArraySize::Dynamic,
            elem: _,
        } => HirLenSource::Header,
        // No length of its own. A pointer wrapper is deliberately not peeled:
        // `HeapOwned(elem)` is a pointer to one `elem` — the headerless
        // `T[N](v)` buffer, a single `new T()`, an `&x` — so answering `Header`
        // for it would read eight bytes below something that never had them.
        HirType::HeapOwned(_)
        | HirType::HeapShared(_)
        | HirType::HeapWeak(_)
        | HirType::Borrow(_)
        | HirType::Nullable(_)
        | HirType::ArenaRef(..)
        | HirType::Ptr(_)
        | HirType::Bounded { .. }
        | HirType::I8
        | HirType::I16
        | HirType::I32
        | HirType::I64
        | HirType::U8
        | HirType::U16
        | HirType::U32
        | HirType::U64
        | HirType::F32
        | HirType::F64
        | HirType::Bool
        | HirType::Char
        | HirType::Unit
        | HirType::String
        | HirType::Tuple(_)
        | HirType::Function(_)
        | HirType::Future(_)
        | HirType::Range(_)
        | HirType::Vec { .. }
        | HirType::User(_)
        | HirType::TraitObject { .. }
        | HirType::TypeParam(_)
        | HirType::Error => HirLenSource::Unknown,
    }
}

/// Run the index-access bounds check against a statically-sized
/// receiver. Shared by `expr::collections::index_access` (rvalue
/// reads) and `expr::lvalue::convert` (writes through `arr[i] = …`)
/// so both surfaces enforce the same compile-time guarantees.
///
/// Emits hard errors only for *provably* bad accesses (literal
/// out-of-range, for-of range overflow, provably-negative index).
/// Unprovable indices are accepted silently — a strict-mode bounds
/// check would reject realistic loops that mutate the index, so the
/// "needs an `if` guard" diagnostic is intentionally not emitted: an
/// unprovable index is accepted and left to the runtime guard
/// (`BoundsCheckPolicy::Checked`).
///
/// Also returns the [`BoundsCheckPolicy`] codegen reads to decide
/// whether to emit the runtime guard: `Elided` when `0 ≤ idx < N` is
/// provable against a statically-known length (or `idx < length(arr)` for
/// a dynamic array, see [`proves_len_bound`]), else `Checked` (the
/// conservative default — codegen guards a static-length receiver and
/// emits a bare GEP for a dynamic receiver). This is the only point the
/// `BoundsScope` range info is live, so the policy is finalised here at
/// lowering rather than in a later analysis pass.
pub(crate) fn check_index_access(
    receiver: &HirExpr,
    idx: &HirExpr,
    scope: &BoundsScope,
    errors: &mut Vec<SemanticError>,
    span: Span,
) -> IndexAccessFacts {
    // Where the length lives, read off the same receiver shape the policy is
    // decided from. This is the last point it is visible: afterwards the same
    // buffer's type reads `HeapOwned(elem)`, with no `Array` marker to tell a
    // static array from a dynamic one — or from an owned object.
    let len_source = len_source_of(&receiver.ty);
    let facts = |check| IndexAccessFacts { check, len_source };
    // Only `Array<T, ?>` participates. A static size carries the length to
    // compare against; a dynamic one has none, so it keeps the runtime guard
    // unless its symbolic `i < length(arr)` bound is proven, and judges its
    // negative-index half with no length. Non-array receivers never get the
    // typed `[N x T]` guard from codegen, so `Checked` is harmless.
    let static_len = match &receiver.ty {
        HirType::Array {
            size: ArraySize::Static(n),
            elem: _,
        } => Some(*n),
        HirType::Array {
            size: ArraySize::Dynamic,
            elem: _,
        } => {
            if proves_len_bound(receiver, idx, scope) {
                return facts(Stamped::new(
                    BoundsCheckPolicy::Elided,
                    PassId::Lowering,
                    Reason::SymbolicLengthGuard,
                ));
            }
            None
        }
        _ => return facts(Stamped::conservative(BoundsCheckPolicy::Checked)),
    };
    // The `[lo, hi[` window the index can take, and the kernel's single
    // `0 <= index < len` judgment of it. This module owns only the translation
    // and the diagnostic; the arithmetic — an `i128` comparison that a window top
    // past `u64::MAX` cannot wrap back inside the array — is the kernel's.
    let r = infer::infer_range(idx, scope);
    match window_standing(r.lo, r.hi, static_len) {
        WindowStanding::InBounds => facts(Stamped::new(
            BoundsCheckPolicy::Elided,
            PassId::Lowering,
            Reason::StaticRangeBelowLength,
        )),
        WindowStanding::Negative => {
            errors.push(SemanticError::index_negative(span));
            facts(Stamped::conservative(BoundsCheckPolicy::Checked))
        }
        WindowStanding::PastBound { lo, hi, len } => {
            errors.push(SemanticError::index_out_of_bounds(lo, hi, len, span));
            facts(Stamped::conservative(BoundsCheckPolicy::Checked))
        }
        WindowStanding::Unknown => facts(Stamped::conservative(BoundsCheckPolicy::Checked)),
    }
}

/// Whether the scope proves `0 <= idx < length(receiver)` for a dynamic
/// array — the condition to elide its runtime bounds guard.
///
/// Both halves are required and both are soundness-critical:
/// - `idx` is a bare binding whose symbolic bound is exactly this receiver's
///   place (`len_bound_of(i) == place_key_of(receiver)`), so
///   `i < length(receiver)` holds; and
/// - `i`'s numeric range proves `lo >= 0`, so the index is non-negative
///   (the runtime guard's `icmp uge` would otherwise catch a negative `i`
///   reinterpreted as a huge unsigned value).
///
/// Anything less — a computed index, an unranged `i`, a length bound
/// against a *different* array — fails the proof and the guard stays.
fn proves_len_bound(receiver: &HirExpr, idx: &HirExpr, scope: &BoundsScope) -> bool {
    let (Some(i), Some(recv_key)) = (place_key_of(idx), place_key_of(receiver)) else {
        return false;
    };
    if scope.len_bound_of(i) != Some(recv_key) {
        return false;
    }
    matches!(scope.range_of(i), Some(r) if matches!(r.lo, Some(lo) if lo >= 0))
}

#[cfg(test)]
#[path = "tests.rs"]
mod tests;

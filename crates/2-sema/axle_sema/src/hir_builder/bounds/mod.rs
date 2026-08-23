//! Compile-time bounds inference for array index access.
//!
//! "Bounds" here means **integer-interval** bounds (`[lo, hi[` value
//! ranges) for bounds-check elision — NOT generic **trait bounds**
//! (`K: Hashable`), which are a wholly distinct concept resolved in
//! `stdlib_class::instantiate::bounds` (E0601).
//!
//! Layout:
//! - [`scope`] — the flow-sensitive state: [`IntRange`] per local plus the
//!   symbolic [`LenKey`] length bounds ([`BoundsScope`]).
//! - [`infer`] — range inference over an `HirExpr`.
//! - [`propagate`] — constraint propagation from `if` / loop conditions.
//! - this module — [`check_index_access`], the single point that reads the
//!   scope and finalises each index's [`axle_hir::BoundsCheckPolicy`].
//!
//! Consumed by [`crate::hir_builder::expr::collections::index_access`] and
//! `expr::lvalue::convert` for the `arr[idx]` proof, and seeded by
//! [`crate::hir_builder::stmt::loops`] (`for-of` induction) and the `if` /
//! `while` guard propagation.

pub mod infer;
pub mod propagate;
pub mod scope;

pub(crate) use scope::{len_key_of, BoundsScope, IntRange};

use crate::error::SemanticError;
use axle_diagnostics::Span;
use axle_hir::{HirExpr, HirExprKind, HirType};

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
///
/// [`BoundsCheckPolicy`]: axle_hir::BoundsCheckPolicy
/// The two facts an index access carries away from lowering: whether its
/// runtime guard is needed, and where the length that guard compares against
/// lives. They are decided by the same receiver match and travel together to
/// the same node, so they are returned together (CONV-014).
#[derive(Debug, Clone, Copy)]
pub(crate) struct IndexAccessFacts {
    pub(crate) check: axle_hir::BoundsCheckPolicy,
    pub(crate) len_source: axle_hir::HirLenSource,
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
/// Enumerated (no `_`): a future receiver type that carries a length would
/// otherwise inherit `Unknown` silently, and `Unknown` is not a neutral answer —
/// it is the value `loop_bounds_hoist` refuses a candidate on and the one
/// codegen has no length to read for. A new `HirType` must be classified here.
pub(crate) fn len_source_of(ty: &HirType) -> axle_hir::HirLenSource {
    match ty {
        HirType::Array {
            size: axle_hir::ArraySize::Static(n),
            elem: _,
        } => axle_hir::HirLenSource::Const(*n),
        HirType::Array {
            size: axle_hir::ArraySize::Dynamic,
            elem: _,
        } => axle_hir::HirLenSource::Header,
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
        | HirType::Task(_)
        | HirType::Future(_)
        | HirType::Range(_)
        | HirType::Vec { .. }
        | HirType::User(_)
        | HirType::TypeParam(_)
        | HirType::Error => axle_hir::HirLenSource::Unknown,
    }
}

pub(crate) fn check_index_access(
    receiver: &HirExpr,
    idx: &HirExpr,
    scope: &BoundsScope,
    errors: &mut Vec<SemanticError>,
    span: Span,
) -> IndexAccessFacts {
    use axle_hir::BoundsCheckPolicy;
    // Where the length lives, read off the same receiver shape the policy is
    // decided from. This is the last point it is visible: afterwards the same
    // buffer's type reads `HeapOwned(elem)`, with no `Array` marker to tell a
    // static array from a dynamic one — or from an owned object.
    let len_source = len_source_of(&receiver.ty);
    let facts = |check| IndexAccessFacts { check, len_source };
    // Receiver-shape gating: only `Array<T, ?>` participates. Static
    // sizes get the full upper-bound check; dynamic sizes still get
    // the negative-index check (`arr[-1]` is wrong regardless of the
    // runtime length). Non-array receivers fall through to the
    // codegen index lowering with no compile-time guarantee.
    let static_len = match &receiver.ty {
        HirType::Array {
            size: axle_hir::ArraySize::Static(n),
            elem: _,
        } => Some(*n),
        HirType::Array {
            size: axle_hir::ArraySize::Dynamic,
            elem: _,
        } => None,
        // Non-array receiver: codegen never emits the typed `[N x T]`
        // guard for it, so the policy is moot — `Checked` is harmless.
        _ => return facts(BoundsCheckPolicy::Checked),
    };
    // Dynamic array: no static length to compare against, but a symbolic
    // `i < length(arr)` proof (from `0..arr.length` or an `i < arr.length`
    // guard) plus a proven non-negative `i` elides the runtime guard.
    if static_len.is_none() && proves_len_bound(receiver, idx, scope) {
        return facts(BoundsCheckPolicy::Elided);
    }
    // `IntRange` is `[lo, hi)` (exclusive on `hi`), so the in-bounds
    // proof is `lo >= 0 && hi <= n`.
    let r = infer::infer_range(idx, scope);
    // An empty range (`lo >= hi`) comes from dead code: an inverted
    // `for i in 5..2`, or contradictory narrowing (`i >= 10 && i < 5`).
    // The body never runs, so prove nothing and disprove nothing —
    // collapse to "unknown" so neither a spurious E0293 fires nor an
    // elision is decided on a range that violates its own `[lo, hi[`
    // invariant. This single guard covers every empty-range provenance.
    let r = match (r.lo, r.hi) {
        (Some(lo), Some(hi)) if lo >= hi => IntRange::unknown(),
        _ => r,
    };
    match (r.lo, r.hi, static_len) {
        // Rejected only when **every** value is negative: `[lo, hi)` is entirely
        // below zero exactly when `hi <= 0`. A range that merely *reaches* below
        // zero (a signed `i % 32` is `[-31, 31]`, a mixed-sign product spans both
        // ways) describes an index that may well be valid, and refusing it would
        // reject a running program; that is what the runtime guard is for.
        //
        // Reading `lo < 0` instead — "may be negative" — was safe only while the
        // domain rarely produced a spanning range, which is a property of how
        // weak the inference was rather than of what the diagnostic means.
        (_, Some(hi), _) if hi <= 0 => {
            errors.push(SemanticError::index_negative(span));
            facts(BoundsCheckPolicy::Checked)
        }
        // Out of bounds when the (exclusive) top `hi` exceeds the length.
        // Tested in the unsigned domain — `hi > 0` here, because the arm above
        // catches every `hi <= 0` — so `hi as u64` is exact and a length past
        // `i64::MAX` cannot wrap `n as i64` negative into a false positive. A
        // separate `lo >= n` term is redundant: `lo < hi <= n` already implies
        // `lo < n`.
        (Some(lo), Some(hi), Some(n)) if (hi as u64) > n => {
            errors.push(SemanticError::index_out_of_bounds(lo, hi, n, span));
            facts(BoundsCheckPolicy::Checked)
        }
        // The mirror: `lo >= 0` (guaranteed above) and `hi <= n` in the
        // same unsigned domain proves every access in range — elide.
        (Some(lo), Some(hi), Some(n)) if lo >= 0 && (hi as u64) <= n => {
            facts(BoundsCheckPolicy::Elided)
        }
        // Static array with an unprovable index → codegen guards it.
        // Dynamic array → codegen emits the bare GEP today.
        _ => facts(BoundsCheckPolicy::Checked),
    }
}

/// Whether the scope proves `0 <= idx < length(receiver)` for a dynamic
/// array — the condition to elide its runtime bounds guard.
///
/// Both halves are required and both are soundness-critical:
/// - `idx` is a bare `Local(i)` whose symbolic bound is exactly this
///   receiver's place (`len_bound_of(i) == len_key_of(receiver)`), so
///   `i < length(receiver)` holds; and
/// - `i`'s numeric range proves `lo >= 0`, so the index is non-negative
///   (the runtime guard's `icmp uge` would otherwise catch a negative `i`
///   reinterpreted as a huge unsigned value).
///
/// Anything less — a computed index, an unranged `i`, a length bound
/// against a *different* array — fails the proof and the guard stays.
fn proves_len_bound(receiver: &HirExpr, idx: &HirExpr, scope: &BoundsScope) -> bool {
    let HirExprKind::Local(i) = &idx.kind else {
        return false;
    };
    let (Some(bound), Some(recv_key)) = (scope.len_bound_of(*i), len_key_of(receiver)) else {
        return false;
    };
    if bound != recv_key {
        return false;
    }
    matches!(scope.range_of(*i), Some(r) if matches!(r.lo, Some(lo) if lo >= 0))
}

#[cfg(test)]
mod tests {
    use super::scope::LenKey;
    use super::*;
    use axle_hir::{ArraySize, BoundsCheckPolicy, HirNodeId, LocalId};

    fn lit(v: i128) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::IntLiteral(v),
        )
    }

    fn local(id: u32) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::Local(LocalId::new(id)),
        )
    }

    fn static_arr(n: u64) -> HirType {
        HirType::Array {
            elem: Box::new(HirType::I32),
            size: ArraySize::Static(n),
        }
    }

    fn dyn_arr() -> HirType {
        HirType::Array {
            elem: Box::new(HirType::I32),
            size: ArraySize::Dynamic,
        }
    }

    /// A receiver expression of a given type — the array being indexed.
    /// Its place is `Local(0)`, so a length bound recorded against
    /// `LenKey::Local(0)` links to it.
    fn recv_of(ty: &HirType) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            ty.clone(),
            HirExprKind::Local(LocalId::new(0)),
        )
    }

    /// Run `check_index_access` and return `(policy, error_count)`.
    fn run(recv: &HirType, idx: &HirExpr, scope: &BoundsScope) -> (BoundsCheckPolicy, usize) {
        let mut errs = Vec::new();
        let f = check_index_access(&recv_of(recv), idx, scope, &mut errs, Span::dummy());
        (f.check, errs.len())
    }

    /// The length source stamped for `recv` — the other half of the pair, which
    /// is decided from the receiver alone. Goes through the whole
    /// `check_index_access` rather than the classifier directly, so it also
    /// proves the two travel together off the same call.
    fn stamped_len_source(recv: &HirType) -> axle_hir::HirLenSource {
        let mut errs = Vec::new();
        check_index_access(
            &recv_of(recv),
            &lit(0),
            &BoundsScope::default(),
            &mut errs,
            Span::dummy(),
        )
        .len_source
    }

    #[test]
    fn test_len_source_static_array_is_the_constant_count() {
        assert_eq!(
            stamped_len_source(&static_arr(8)),
            axle_hir::HirLenSource::Const(8)
        );
    }

    #[test]
    fn test_len_source_dynamic_array_is_the_header() {
        assert_eq!(
            stamped_len_source(&dyn_arr()),
            axle_hir::HirLenSource::Header
        );
    }

    #[test]
    fn test_len_source_non_array_receiver_is_unknown() {
        // The conservative value, and the one that keeps a consumer from
        // moving a check that reads a length which may not be there.
        assert_eq!(
            stamped_len_source(&HirType::I64),
            axle_hir::HirLenSource::Unknown
        );
    }

    #[test]
    fn literal_in_range_is_elided() {
        let (p, n) = run(&static_arr(4), &lit(2), &BoundsScope::new());
        assert_eq!(p, BoundsCheckPolicy::Elided);
        assert_eq!(n, 0);
    }

    #[test]
    fn induction_range_in_bounds_is_elided() {
        // `i ∈ [0, 4)` against `i32[4]` — provably safe.
        let mut s = BoundsScope::new();
        s.bind_local(LocalId::new(0), IntRange::from_range(0, 4));
        let (p, n) = run(&static_arr(4), &local(0), &s);
        assert_eq!(p, BoundsCheckPolicy::Elided);
        assert_eq!(n, 0);
    }

    #[test]
    fn unknown_local_is_checked_without_error() {
        let (p, n) = run(&static_arr(4), &local(0), &BoundsScope::new());
        assert_eq!(p, BoundsCheckPolicy::Checked);
        assert_eq!(n, 0);
    }

    #[test]
    fn literal_out_of_range_is_checked_and_errors() {
        // E0293 still fires; policy is moot (hard error aborts build).
        let (p, n) = run(&static_arr(4), &lit(5), &BoundsScope::new());
        assert_eq!(p, BoundsCheckPolicy::Checked);
        assert_eq!(n, 1);
    }

    #[test]
    fn negative_literal_is_checked_and_errors() {
        // E0294 still fires.
        let (p, n) = run(&static_arr(4), &lit(-1), &BoundsScope::new());
        assert_eq!(p, BoundsCheckPolicy::Checked);
        assert_eq!(n, 1);
    }

    #[test]
    fn dynamic_array_unknown_index_is_checked_without_error() {
        // No static length → `Checked`; codegen emits the bare GEP for
        // a dynamic receiver. No diagnostic.
        let (p, n) = run(&dyn_arr(), &local(0), &BoundsScope::new());
        assert_eq!(p, BoundsCheckPolicy::Checked);
        assert_eq!(n, 0);
    }

    /// Bind `i` (`Local(1)`) below `length(arr)` where `arr` is the
    /// receiver's place (`Local(0)`), with `i >= 0`. Mirrors
    /// `for i in 0..arr.length { arr[i] }`.
    fn scope_with_len_bound() -> BoundsScope {
        let mut s = BoundsScope::new();
        s.bind_local(
            LocalId::new(1),
            IntRange {
                lo: Some(0),
                hi: None,
            },
        );
        s.bind_len_bound(LocalId::new(1), LenKey::Local(0));
        s
    }

    #[test]
    fn dynamic_array_with_len_bound_and_nonneg_index_is_elided() {
        let (p, n) = run(&dyn_arr(), &local(1), &scope_with_len_bound());
        assert_eq!(p, BoundsCheckPolicy::Elided);
        assert_eq!(n, 0);
    }

    #[test]
    fn dynamic_array_len_bound_against_other_array_is_checked() {
        // `i < length(other)` proves nothing about `this[i]` — the bound
        // is keyed to `Local(0)` but the receiver here is `Local(5)`.
        let s = scope_with_len_bound();
        let other = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            dyn_arr(),
            HirExprKind::Local(LocalId::new(5)),
        );
        let mut errs = Vec::new();
        let p = check_index_access(&other, &local(1), &s, &mut errs, Span::dummy());
        assert_eq!(p.check, BoundsCheckPolicy::Checked);
    }

    #[test]
    fn dynamic_array_len_bound_without_nonneg_lower_is_checked() {
        // `i < length(arr)` alone does not prove `i >= 0`; a negative `i`
        // reinterpreted unsigned would slip past. Without the lower bound
        // the guard must stay.
        let mut s = BoundsScope::new();
        s.bind_len_bound(LocalId::new(1), LenKey::Local(0));
        let (p, _) = run(&dyn_arr(), &local(1), &s);
        assert_eq!(p, BoundsCheckPolicy::Checked);
    }

    #[test]
    fn clear_len_bounds_reinstates_the_guard() {
        let mut s = scope_with_len_bound();
        s.clear_len_bounds();
        let (p, _) = run(&dyn_arr(), &local(1), &s);
        assert_eq!(p, BoundsCheckPolicy::Checked);
    }

    #[test]
    fn invalidate_array_local_drops_dependent_len_bound() {
        // Reassigning the array (`Local(0)`) invalidates `i`'s bound
        // against its length even though the *index* was untouched.
        let mut s = scope_with_len_bound();
        s.invalidate_local(LocalId::new(0));
        let (p, _) = run(&dyn_arr(), &local(1), &s);
        assert_eq!(p, BoundsCheckPolicy::Checked);
    }

    #[test]
    fn address_of_index_poisons_its_len_bound() {
        // `&i` (index `Local(1)`) opens an opaque mutation channel, so the
        // proof `i < length(arr)` must be dropped — `arr[i]` re-guards.
        let mut s = scope_with_len_bound();
        s.invalidate_place_key(LenKey::Local(1));
        let (p, _) = run(&dyn_arr(), &local(1), &s);
        assert_eq!(p, BoundsCheckPolicy::Checked);
    }

    #[test]
    fn address_of_array_param_poisons_dependent_len_bound() {
        // `&arr` where `arr` is a param place: the length may change
        // through the pointer, so every index bounded by it re-guards.
        let mut s = BoundsScope::new();
        s.bind_local(
            LocalId::new(1),
            IntRange {
                lo: Some(0),
                hi: None,
            },
        );
        s.bind_len_bound(LocalId::new(1), LenKey::Param(3));
        s.invalidate_place_key(LenKey::Param(3));
        // Receiver is the param array `Param(3)`.
        let recv = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            dyn_arr(),
            HirExprKind::Param(axle_hir::ParamId::new(3)),
        );
        let mut errs = Vec::new();
        let p = check_index_access(&recv, &local(1), &s, &mut errs, Span::dummy());
        assert_eq!(p.check, BoundsCheckPolicy::Checked);
    }

    #[test]
    fn non_array_receiver_is_checked_without_error() {
        let (p, n) = run(&HirType::I32, &local(0), &BoundsScope::new());
        assert_eq!(p, BoundsCheckPolicy::Checked);
        assert_eq!(n, 0);
    }

    #[test]
    fn test_check_index_access_empty_range_is_checked_without_error() {
        // An inverted/empty pinned range (`lo >= hi`, from `for i in
        // 5..2` or contradictory narrowing) is dead code: no spurious
        // E0293, no elision, just the conservative `Checked`.
        let mut s = BoundsScope::new();
        s.bind_local(LocalId::new(0), IntRange::from_range(5, 2));
        let (p, n) = run(&static_arr(6), &local(0), &s);
        assert_eq!(p, BoundsCheckPolicy::Checked);
        assert_eq!(n, 0);
    }

    #[test]
    fn test_check_index_access_empty_range_small_array_no_false_oob() {
        // Same inverted range against a smaller array must NOT raise the
        // out-of-bounds error (the bug the empty-range guard closes).
        let mut s = BoundsScope::new();
        s.bind_local(LocalId::new(0), IntRange::from_range(5, 2));
        let (p, n) = run(&static_arr(4), &local(0), &s);
        assert_eq!(p, BoundsCheckPolicy::Checked);
        assert_eq!(n, 0);
    }

    #[test]
    fn test_check_index_access_degenerate_equal_range_is_checked() {
        // `lo == hi` is the canonical empty range (zero-width): unknown.
        let mut s = BoundsScope::new();
        s.bind_local(LocalId::new(0), IntRange::from_range(3, 3));
        let (p, n) = run(&static_arr(8), &local(0), &s);
        assert_eq!(p, BoundsCheckPolicy::Checked);
        assert_eq!(n, 0);
    }
}

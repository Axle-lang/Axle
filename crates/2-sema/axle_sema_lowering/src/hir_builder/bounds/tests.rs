//! Unit tests of the `bounds` module.

use axle_hir_core::ids::{HirNodeId, LocalId, ParamId};
use axle_hir_core::ty::ArraySize;
use axle_hir_core::verdict::BoundsCheckPolicy;

use axle_hir::expr::{Binding, HirExprKind};

use super::*;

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
/// `Binding::Local(LocalId::new(0))` links to it.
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
    (f.check.value, errs.len())
}

/// The length source stamped for `recv` — the other half of the pair, which
/// is decided from the receiver alone. Goes through the whole
/// `check_index_access` rather than the classifier directly, so it also
/// proves the two travel together off the same call.
fn stamped_len_source(recv: &HirType) -> axle_hir_core::verdict::HirLenSource {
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
    assert_eq!(stamped_len_source(&static_arr(8)), HirLenSource::Const(8));
}

#[test]
fn test_len_source_dynamic_array_is_the_header() {
    assert_eq!(stamped_len_source(&dyn_arr()), HirLenSource::Header);
}

#[test]
fn test_len_source_non_array_receiver_is_unknown() {
    // The conservative value, and the one that keeps a consumer from
    // moving a check that reads a length which may not be there.
    assert_eq!(stamped_len_source(&HirType::I64), HirLenSource::Unknown);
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
    s.bind_place(Binding::Local(LocalId::new(0)), IntRange::from_range(0, 4));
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

#[test]
fn dynamic_array_negative_literal_is_checked_and_errors() {
    // A dynamic receiver has no length to compare against, but `arr[-1]` is
    // wrong regardless of it: the negative half needs no length, so E0294
    // fires on the same judgment a static receiver gets.
    let (p, n) = run(&dyn_arr(), &lit(-1), &BoundsScope::new());
    assert_eq!(p, BoundsCheckPolicy::Checked);
    assert_eq!(n, 1);
}

/// Bind `i` (`Local(1)`) below `length(arr)` where `arr` is the
/// receiver's place (`Local(0)`), with `i >= 0`. Mirrors
/// `for i in 0..arr.length { arr[i] }`.
fn scope_with_len_bound() -> BoundsScope {
    let mut s = BoundsScope::new();
    s.bind_place(
        Binding::Local(LocalId::new(1)),
        IntRange {
            lo: Some(0),
            hi: None,
        },
    );
    s.bind_len_bound(
        Binding::Local(LocalId::new(1)),
        Binding::Local(LocalId::new(0)),
    );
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
    assert_eq!(p.check, Stamped::conservative(BoundsCheckPolicy::Checked));
}

#[test]
fn dynamic_array_len_bound_without_nonneg_lower_is_checked() {
    // `i < length(arr)` alone does not prove `i >= 0`; a negative `i`
    // reinterpreted unsigned would slip past. Without the lower bound
    // the guard must stay.
    let mut s = BoundsScope::new();
    s.bind_len_bound(
        Binding::Local(LocalId::new(1)),
        Binding::Local(LocalId::new(0)),
    );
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
    s.invalidate_place(Binding::Local(LocalId::new(0)));
    let (p, _) = run(&dyn_arr(), &local(1), &s);
    assert_eq!(p, BoundsCheckPolicy::Checked);
}

#[test]
fn address_of_index_poisons_its_len_bound() {
    // `&i` (index `Local(1)`) opens an opaque mutation channel, so the
    // proof `i < length(arr)` must be dropped — `arr[i]` re-guards.
    let mut s = scope_with_len_bound();
    s.invalidate_place(Binding::Local(LocalId::new(1)));
    let (p, _) = run(&dyn_arr(), &local(1), &s);
    assert_eq!(p, BoundsCheckPolicy::Checked);
}

#[test]
fn address_of_array_param_poisons_dependent_len_bound() {
    // `&arr` where `arr` is a param place: the length may change
    // through the pointer, so every index bounded by it re-guards.
    let mut s = BoundsScope::new();
    s.bind_place(
        Binding::Local(LocalId::new(1)),
        IntRange {
            lo: Some(0),
            hi: None,
        },
    );
    s.bind_len_bound(
        Binding::Local(LocalId::new(1)),
        Binding::Param(ParamId::new(3)),
    );
    s.invalidate_place(Binding::Param(ParamId::new(3)));
    // Receiver is the param array `Param(3)`.
    let recv = HirExpr::new(
        HirNodeId::new(0),
        Span::dummy(),
        dyn_arr(),
        HirExprKind::Param(ParamId::new(3)),
    );
    let mut errs = Vec::new();
    let p = check_index_access(&recv, &local(1), &s, &mut errs, Span::dummy());
    assert_eq!(p.check, Stamped::conservative(BoundsCheckPolicy::Checked));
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
    s.bind_place(Binding::Local(LocalId::new(0)), IntRange::from_range(5, 2));
    let (p, n) = run(&static_arr(6), &local(0), &s);
    assert_eq!(p, BoundsCheckPolicy::Checked);
    assert_eq!(n, 0);
}

#[test]
fn test_check_index_access_empty_range_small_array_no_false_oob() {
    // Same inverted range against a smaller array must NOT raise the
    // out-of-bounds error (the bug the empty-range guard closes).
    let mut s = BoundsScope::new();
    s.bind_place(Binding::Local(LocalId::new(0)), IntRange::from_range(5, 2));
    let (p, n) = run(&static_arr(4), &local(0), &s);
    assert_eq!(p, BoundsCheckPolicy::Checked);
    assert_eq!(n, 0);
}

#[test]
fn test_check_index_access_degenerate_equal_range_is_checked() {
    // `lo == hi` is the canonical empty range (zero-width): unknown.
    let mut s = BoundsScope::new();
    s.bind_place(Binding::Local(LocalId::new(0)), IntRange::from_range(3, 3));
    let (p, n) = run(&static_arr(8), &local(0), &s);
    assert_eq!(p, BoundsCheckPolicy::Checked);
    assert_eq!(n, 0);
}

#[test]
fn test_check_index_access_window_top_past_u64_max_is_out_of_bounds() {
    // A `u64` index window is `[0, u64::MAX + 1)`, top `2^64`. Read back
    // as a `u64` that top is `0`, which against a length-4 array would read
    // as inside the bound and elide a guard on an access past the end.
    // Judged in `i128` the top stays past the bound and is reported (E0293).
    let mut s = BoundsScope::new();
    s.bind_place(
        Binding::Local(LocalId::new(0)),
        IntRange::from_range(0, 1i128 << 64),
    );
    let (p, n) = run(&static_arr(4), &local(0), &s);
    assert_eq!(p, BoundsCheckPolicy::Checked);
    assert_eq!(n, 1);
}

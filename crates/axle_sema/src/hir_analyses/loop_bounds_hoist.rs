//! Loop bounds-check hoisting — replace a `for (i of L..n)` loop's
//! per-iteration `arr[i]` guard with ONE precheck `n <= arr.length`
//! emitted before the loop.
//!
//! # Pipeline role
//!
//! The third bounds-elision analysis, beside [`super::range`] (interval
//! proof for a static length) and [`super::bounds_dom`] (a dominated
//! duplicate guard). Those target accesses provable *at compile time*;
//! this one targets the `for (i of L..n) { arr[i] }` shape where the loop
//! bound `n` is a runtime value unrelated to `arr.length`. A per-iteration
//! `icmp uge i, length → trap` cannot be proved away — but it is
//! loop-invariant: `i < n` for every iteration, so if `n <= length(arr)`
//! holds once at entry, every `arr[i]` is in bounds. The pass stamps that
//! single precheck onto the loop ([`HirForOfStmt::bounds_prechecks`]) and
//! flips each `arr[i]` guard to `Elided`; codegen emits the preheader
//! trap and bare GEPs (CONV-001, no codegen shape decision).
//!
//! # Soundness (paramount)
//!
//! A wrongly-hoisted guard is an out-of-bounds access with the trap gone,
//! so the precheck is emitted only when the array's length is provably
//! constant for the whole loop and the bound provably covers every index:
//!
//!   * **Exclusive range from a non-negative literal lower bound.**
//!     `for (i of L..n)` with `L` a literal `>= 0` gives `L <= i < n`, so
//!     `i >= 0` and the max index is `n - 1`; `n <= length` ⇒ in bounds.
//!     An inclusive `..=` (max index `n`) or a non-literal / negative `L`
//!     is refused.
//!   * **Array loop-invariant.** The precheck reads `length(arr)` once at
//!     entry, so it is valid across iterations only if nothing in the body
//!     changes `arr` or its length: the loop body must be **call-free**
//!     (a callee could reallocate through an alias) and `arr` must never be
//!     reassigned or have its address taken. An element store `arr[i] = …`
//!     is fine — it changes neither the base pointer nor the length.
//!   * **In scope at the preheader.** An array declared *inside* the body
//!     does not exist before the loop and its length is per-iteration, so a
//!     body-local binding is never a candidate.
//!
//! Like its siblings the pass only ever writes `Elided`: an un-run pass, or
//! a loop it cannot prove, keeps every per-iteration guard.

use axle_hir::visitor::{
    walk_hir_expr, walk_hir_expr_mut, walk_hir_lvalue, walk_hir_lvalue_mut, walk_hir_stmt,
    HirVisit, HirVisitMut,
};
use axle_hir::{
    BoundsCheckPolicy, HirBoundsPrecheck, HirExpr, HirExprKind, HirForOfStmt, HirForPattern,
    HirLValue, HirProgram, HirStmt, HirStmtKind, HirType, LocalId,
};
use std::collections::{HashMap, HashSet};

/// The place identity of a candidate array — a bare binding (`Local` /
/// `Param`) or a field of one (`self.data`, `obj.field`): the shapes whose
/// length is stable across a call-free loop and resolvable at the preheader.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum ArrayKey {
    Local(u32),
    Param(u32),
    /// `base.field` — the field is identified by its owning place and index.
    Field {
        base: FieldBase,
        index: u32,
    },
}

/// The place a field array hangs off — the method receiver (`self.data`) or
/// a bound object (`obj.data`). Each is stable across a call-free loop.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum FieldBase {
    SelfExpr,
    Local(u32),
    Param(u32),
}

fn array_key(expr: &HirExpr) -> Option<ArrayKey> {
    if !is_array(&expr.ty) {
        return None;
    }
    match &expr.kind {
        HirExprKind::Local(id) => Some(ArrayKey::Local(id.0)),
        HirExprKind::Param(id) => Some(ArrayKey::Param(id.0)),
        HirExprKind::Field(f) => field_base(&f.receiver).map(|base| ArrayKey::Field {
            base,
            index: f.index,
        }),
        _ => None,
    }
}

/// The [`FieldBase`] of a field-access receiver, or `None` for a receiver
/// this pass does not model (a nested field, an index, a call result).
fn field_base(receiver: &HirExpr) -> Option<FieldBase> {
    match &receiver.kind {
        HirExprKind::SelfExpr => Some(FieldBase::SelfExpr),
        HirExprKind::Local(id) => Some(FieldBase::Local(id.0)),
        HirExprKind::Param(id) => Some(FieldBase::Param(id.0)),
        _ => None,
    }
}

fn is_array(ty: &HirType) -> bool {
    matches!(ty, HirType::Array { .. })
}

/// Stamp loop bounds prechecks across every function body.
pub(crate) fn run(program: &mut HirProgram) {
    for function in &mut program.functions {
        let mut hoister = Hoister;
        hoister.visit_block(&mut function.body);
    }
}

/// Walks the whole body; at each `for-of` attempts the hoist, then
/// descends so nested loops are handled too.
struct Hoister;

impl HirVisitMut for Hoister {
    fn visit_stmt(&mut self, stmt: &mut HirStmt) {
        if let HirStmtKind::ForOf(fo) = &mut stmt.kind {
            try_hoist(fo);
        }
        axle_hir::visitor::walk_hir_stmt_mut(self, stmt);
    }
}

/// The exclusive upper bound's induction variable and non-negative literal
/// lower bound, when `fo` is `for (i of L..n)` with `L >= 0` a literal and
/// an **exclusive** range. `None` disqualifies the loop from hoisting.
fn hoistable_shape(fo: &HirForOfStmt) -> Option<LocalId> {
    let HirForPattern::Identifier(induction) = &fo.pattern else {
        return None;
    };
    let HirExprKind::RangeBinary(rb) = &fo.iterable.kind else {
        return None;
    };
    if rb.inclusive {
        return None;
    }
    let HirExprKind::IntLiteral(lo) = &peel_widening_cast(&rb.lo).kind else {
        return None;
    };
    (*lo >= 0).then_some(*induction)
}

/// See through a value-preserving `IntWidening` cast — the idiomatic
/// `0 as i64` lower bound is still the literal `0`. A truncating cast is
/// NOT peeled: `129 as i8` is `-127`, so its sign cannot be read off the
/// pre-cast literal.
fn peel_widening_cast(expr: &HirExpr) -> &HirExpr {
    match &expr.kind {
        HirExprKind::Cast(c) if matches!(c.kind, axle_hir::CastKind::IntWidening) => {
            peel_widening_cast(&c.expr)
        }
        _ => expr,
    }
}

fn try_hoist(fo: &mut HirForOfStmt) {
    let Some(induction) = hoistable_shape(fo) else {
        return;
    };
    // Read pass: candidate arrays + loop-invariance facts.
    let mut scan = BodyScan {
        induction,
        indexed: HashMap::new(),
        mutated: HashSet::new(),
        declared_in_body: HashSet::new(),
        has_call: false,
    };
    scan.visit_block(&fo.body);

    // A user call anywhere disqualifies every array (an alias could
    // realloc). Pure builtins (`sortKey`, `compare`, SIMD ops, `print`)
    // touch no array length, so they are not counted (see `BodyScan`).
    if scan.has_call {
        return;
    }
    // Keep only arrays that are loop-invariant and live before the loop.
    let safe: HashSet<ArrayKey> = scan
        .indexed
        .keys()
        .copied()
        .filter(|k| !is_mutated(k, &scan.mutated) && !declared_in_body(k, &scan.declared_in_body))
        .collect();
    if safe.is_empty() {
        return;
    }

    // Write pass: flip the guards of the safe arrays' `arr[i]` accesses.
    let mut flip = GuardFlipper {
        induction,
        safe: &safe,
    };
    flip.visit_block(&mut fo.body);

    // One precheck per safe array, in a stable order (sorted by the
    // representative receiver's place) so the emission is deterministic.
    let mut prechecks: Vec<(ArrayKey, HirExpr)> = scan
        .indexed
        .into_iter()
        .filter(|(k, _)| safe.contains(k))
        .collect();
    prechecks.sort_by_key(|(k, _)| match k {
        ArrayKey::Local(id) => (0u8, 0u32, *id),
        ArrayKey::Param(id) => (1u8, 0u32, *id),
        ArrayKey::Field { base, index } => {
            let base_id = match base {
                FieldBase::SelfExpr => 0,
                FieldBase::Local(id) => *id,
                FieldBase::Param(id) => *id,
            };
            (2u8, base_id, *index)
        }
    });
    fo.bounds_prechecks = prechecks
        .into_iter()
        .map(|(_, receiver)| HirBoundsPrecheck { receiver })
        .collect();
}

/// Whether `key`'s length may have changed in the body: the place itself
/// was reassigned / address-taken, or — for a field array — its base
/// binding was reassigned (which swaps the whole object, and with it the
/// field). A `self`-based field is stable (the receiver is never reassigned).
fn is_mutated(key: &ArrayKey, mutated: &HashSet<ArrayKey>) -> bool {
    if mutated.contains(key) {
        return true;
    }
    match key {
        ArrayKey::Field {
            base: FieldBase::Local(id),
            ..
        } => mutated.contains(&ArrayKey::Local(*id)),
        ArrayKey::Field {
            base: FieldBase::Param(id),
            ..
        } => mutated.contains(&ArrayKey::Param(*id)),
        _ => false,
    }
}

/// Whether the array (or a field array's base) is declared inside the loop
/// body — a per-iteration binding that does not exist at the preheader.
fn declared_in_body(key: &ArrayKey, declared: &HashSet<u32>) -> bool {
    match key {
        ArrayKey::Local(id)
        | ArrayKey::Field {
            base: FieldBase::Local(id),
            ..
        } => declared.contains(id),
        _ => false,
    }
}

/// Collects, over a loop body: arrays indexed by the induction variable
/// (with a representative receiver), arrays reassigned / address-taken,
/// locals declared inside the body, and whether any call is present.
struct BodyScan {
    induction: LocalId,
    indexed: HashMap<ArrayKey, HirExpr>,
    mutated: HashSet<ArrayKey>,
    declared_in_body: HashSet<u32>,
    has_call: bool,
}

impl BodyScan {
    /// Record `arr[idx]` as a candidate when `idx` is exactly the induction
    /// variable, the receiver is a bare array place, and the guard is still
    /// `Checked` (an already-elided access needs no precheck).
    fn note_index(&mut self, receiver: &HirExpr, idx: &HirExpr, check: BoundsCheckPolicy) {
        if !matches!(check, BoundsCheckPolicy::Checked) {
            return;
        }
        if !matches!(&idx.kind, HirExprKind::Local(i) if *i == self.induction) {
            return;
        }
        if let Some(key) = array_key(receiver) {
            self.indexed.entry(key).or_insert_with(|| receiver.clone());
        }
    }
}

impl HirVisit for BodyScan {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        if let HirStmtKind::VariableDecl(decl) = &stmt.kind {
            self.declared_in_body.insert(decl.local.0);
        }
        walk_hir_stmt(self, stmt);
    }

    fn visit_expr(&mut self, expr: &HirExpr) {
        match &expr.kind {
            HirExprKind::Index(i) => self.note_index(&i.receiver, &i.idx, i.check),
            // A call that runs user code can reach an array through an
            // alias and reallocate it. A pure builtin / SIMD op cannot
            // (it computes over values), so it is not counted — this is
            // what lets a loop body call `sortKey` / `compare` and still
            // hoist.
            HirExprKind::Call(c) if runs_user_code(&c.target) => self.has_call = true,
            HirExprKind::Spawn(_)
            | HirExprKind::Await(_)
            | HirExprKind::CoroCreate(_)
            | HirExprKind::AwaitTimeout(_) => self.has_call = true,
            // `&arr` opens an opaque mutation channel to the array binding.
            HirExprKind::AddrOf(inner) => {
                if let Some(key) = array_key(inner) {
                    self.mutated.insert(key);
                }
            }
            _ => {}
        }
        walk_hir_expr(self, expr);
    }

    fn visit_lvalue(&mut self, lvalue: &HirLValue) {
        match lvalue {
            // Reassigning the whole binding changes its length.
            HirLValue::Local(id) => {
                self.mutated.insert(ArrayKey::Local(id.0));
            }
            HirLValue::Param(id) => {
                self.mutated.insert(ArrayKey::Param(id.0));
            }
            // Reassigning a field (`self.data = other`) swaps the array.
            HirLValue::Field {
                receiver, index, ..
            } => {
                if let Some(base) = field_base(receiver) {
                    self.mutated.insert(ArrayKey::Field {
                        base,
                        index: *index,
                    });
                }
            }
            // An element store `arr[i] = v` leaves the length untouched but
            // is itself a candidate access to elide.
            HirLValue::Index {
                receiver,
                idx,
                check,
                ..
            } => self.note_index(receiver, idx, *check),
            _ => {}
        }
        walk_hir_lvalue(self, lvalue);
    }
}

/// Whether a call target runs arbitrary user code (and so could reallocate
/// an array through an alias). Pure builtins and SIMD ops compute over
/// values and never reach the caller's array bindings, so they are safe in
/// a hoisted loop body.
fn runs_user_code(target: &axle_hir::HirCallTarget) -> bool {
    use axle_hir::HirCallTarget;
    !matches!(
        target,
        HirCallTarget::Builtin(_) | HirCallTarget::VectorBuiltin { .. }
    )
}

/// Flips the guard to `Elided` on every `arr[i]` (read or element store)
/// whose array is in the proven-safe set and whose index is the induction
/// variable — the exact accesses [`BodyScan`] collected.
struct GuardFlipper<'a> {
    induction: LocalId,
    safe: &'a HashSet<ArrayKey>,
}

impl<'a> GuardFlipper<'a> {
    fn should_elide(&self, receiver: &HirExpr, idx: &HirExpr, check: BoundsCheckPolicy) -> bool {
        matches!(check, BoundsCheckPolicy::Checked)
            && matches!(&idx.kind, HirExprKind::Local(i) if *i == self.induction)
            && array_key(receiver).is_some_and(|k| self.safe.contains(&k))
    }
}

impl<'a> HirVisitMut for GuardFlipper<'a> {
    fn visit_expr(&mut self, expr: &mut HirExpr) {
        if let HirExprKind::Index(i) = &mut expr.kind {
            if self.should_elide(&i.receiver, &i.idx, i.check) {
                i.check = BoundsCheckPolicy::Elided;
            }
        }
        walk_hir_expr_mut(self, expr);
    }

    fn visit_lvalue(&mut self, lvalue: &mut HirLValue) {
        if let HirLValue::Index {
            receiver,
            idx,
            check,
            ..
        } = lvalue
        {
            if self.should_elide(receiver, idx, *check) {
                *check = BoundsCheckPolicy::Elided;
            }
        }
        walk_hir_lvalue_mut(self, lvalue);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axle_diagnostics::Span;
    use axle_hir::{HirBlock, HirLoopMeta, HirNodeId, HirRangeBinary};

    fn int(v: i64) -> HirExpr {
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

    fn for_of(lo: HirExpr, hi: HirExpr, inclusive: bool) -> HirForOfStmt {
        let range = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::Range(Box::new(HirType::I32)),
            HirExprKind::RangeBinary(HirRangeBinary {
                inclusive,
                lo: Box::new(lo),
                hi: Box::new(hi),
                signedness: axle_hir::RangeSignedness::default(),
            }),
        );
        HirForOfStmt {
            pattern: HirForPattern::Identifier(LocalId::new(7)),
            iterable: range,
            body: HirBlock::empty(Span::dummy()),
            bounds_prechecks: Vec::new(),
            has_outer_continue: false,
            meta: HirLoopMeta::default(),
        }
    }

    #[test]
    fn shape_accepts_exclusive_range_from_zero() {
        // `for (i of 0..n)` — the hoistable shape; induction is `Local(7)`.
        let fo = for_of(int(0), local(0), false);
        assert_eq!(hoistable_shape(&fo), Some(LocalId::new(7)));
    }

    #[test]
    fn shape_rejects_inclusive_range() {
        // `0..=n` admits `i == n`, one past the last valid index.
        let fo = for_of(int(0), local(0), true);
        assert_eq!(hoistable_shape(&fo), None);
    }

    #[test]
    fn shape_rejects_negative_lower_bound() {
        // A negative lower bound can index below zero.
        let fo = for_of(int(-1), local(0), false);
        assert_eq!(hoistable_shape(&fo), None);
    }

    #[test]
    fn shape_rejects_non_literal_lower_bound() {
        // `m..n` — an unproven lower bound is not accepted.
        let fo = for_of(local(1), local(0), false);
        assert_eq!(hoistable_shape(&fo), None);
    }

    #[test]
    fn self_field_is_stable_when_only_base_locals_mutate() {
        // `self.data` is invalidated only by a direct `self.data = …`,
        // never by a reassignment of some unrelated local.
        let key = ArrayKey::Field {
            base: FieldBase::SelfExpr,
            index: 0,
        };
        let mut mutated = HashSet::new();
        mutated.insert(ArrayKey::Local(9));
        assert!(!is_mutated(&key, &mutated));
        mutated.insert(key);
        assert!(is_mutated(&key, &mutated));
    }

    #[test]
    fn local_field_invalidated_when_its_base_is_reassigned() {
        // `obj.data` becomes stale when `obj` itself is reassigned —
        // the field now hangs off a different object.
        let key = ArrayKey::Field {
            base: FieldBase::Local(3),
            index: 1,
        };
        let mut mutated = HashSet::new();
        mutated.insert(ArrayKey::Local(3));
        assert!(is_mutated(&key, &mutated));
    }

    #[test]
    fn local_field_disqualified_when_base_declared_in_body() {
        // `obj.data` where `obj` is a per-iteration binding has no stable
        // preheader identity.
        let key = ArrayKey::Field {
            base: FieldBase::Local(5),
            index: 0,
        };
        let mut declared = HashSet::new();
        declared.insert(5u32);
        assert!(declared_in_body(&key, &declared));
        // A `self`-based field never depends on a body-local.
        let self_key = ArrayKey::Field {
            base: FieldBase::SelfExpr,
            index: 0,
        };
        assert!(!declared_in_body(&self_key, &declared));
    }

    #[test]
    fn builtin_calls_do_not_disqualify_the_loop() {
        use axle_hir::{BuiltinId, HirCallTarget};
        assert!(!runs_user_code(&HirCallTarget::Builtin(BuiltinId::new(0))));
        assert!(runs_user_code(&HirCallTarget::Function(
            axle_hir::FunctionId::new(0)
        )));
    }
}

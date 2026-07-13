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

/// The place identity of a candidate array — a bare `Local` / `Param`,
/// the only shapes whose length is stable and resolvable at the preheader.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum ArrayKey {
    Local(u32),
    Param(u32),
}

fn array_key(expr: &HirExpr) -> Option<ArrayKey> {
    match &expr.kind {
        HirExprKind::Local(id) if is_array(&expr.ty) => Some(ArrayKey::Local(id.0)),
        HirExprKind::Param(id) if is_array(&expr.ty) => Some(ArrayKey::Param(id.0)),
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
    let HirExprKind::IntLiteral(lo) = &rb.lo.kind else {
        return None;
    };
    (*lo >= 0).then_some(*induction)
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

    // A call anywhere disqualifies every array (an alias could realloc).
    if scan.has_call {
        return;
    }
    // Keep only arrays that are loop-invariant and live before the loop.
    let safe: HashSet<ArrayKey> = scan
        .indexed
        .keys()
        .copied()
        .filter(|k| !scan.mutated.contains(k) && !declared_in_body(k, &scan.declared_in_body))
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
        ArrayKey::Local(id) => (0u8, *id),
        ArrayKey::Param(id) => (1u8, *id),
    });
    fo.bounds_prechecks = prechecks
        .into_iter()
        .map(|(_, receiver)| HirBoundsPrecheck { receiver })
        .collect();
}

fn declared_in_body(key: &ArrayKey, declared: &HashSet<u32>) -> bool {
    matches!(key, ArrayKey::Local(id) if declared.contains(id))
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
            // A call / spawn / await can reach `arr` through an alias and
            // reallocate it, so its length is no longer loop-invariant.
            HirExprKind::Call(_)
            | HirExprKind::Spawn(_)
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
}

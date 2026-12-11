//! The facts an assignment proves, recorded on the node being built: the
//! difference edges it seeds, the shifts, masks, quotients and products the
//! solver bounds later, and the terms a rebind retires by composition.
//!
//! Build mode only: a stamping walk records nothing.

use axle_common::IntKind;

use axle_hir::expr::{HirExpr, HirExprKind};

use axle_sema_kernel::relational::CoincidentKeys;

use super::shape::{alloc_class, place_field, place_of_binding};
use super::Cfg;
use crate::hir_analyses::relational::domain::decompose::{
    mask_operands, operand_affine, product_operand, quotient_operand, to_edge,
};
use crate::hir_analyses::relational::domain::terms::{Rel, Term};
use crate::hir_analyses::relational::graph::cfg_types::{MaskRec, ProductRec, QuotientRec, Shift};
use crate::hir_analyses::relational::graph::extract::{len_of_target, lvalue_term};
use crate::hir_analyses::relational::graph::seed::{literal_step, seed_assign};

impl Cfg<'_> {
    /// Seed the equality / bound an `Assign` expression proves — shared by the
    /// statement and block-tail positions (a constructor's last field store is
    /// often the block's tail expression, not a statement).
    pub(crate) fn seed_if_assign(&mut self, e: &HirExpr) {
        if let HirExprKind::Assign(a) = &e.kind {
            if let Some(target) = lvalue_term(&a.target, &self.self_aliases, self.receiver) {
                // An assignment expression is typed by its target.
                self.seed(target, e.ty.int_kind(), &a.value);
            }
        }
        if let Some((target, step)) = literal_step(e, self.receiver) {
            if let Some(target) = lvalue_term(target, &self.self_aliases, self.receiver) {
                self.shift(target, e.ty.int_kind(), step);
            }
        }
    }

    /// Record that `target` moved by `step`, so the solver shifts its bounds by
    /// the step rather than killing them with the write (Build only).
    ///
    /// Without an integer kind the sum's wrap is unknown, so nothing is recorded
    /// and the write kills the target's relations instead.
    fn shift(&mut self, target: Term, kind: Option<IntKind>, step: i128) {
        if !self.mode.is_build() || step == 0 {
            return;
        }
        let Some(kind) = kind else {
            return;
        };
        if matches!(target, Term::Field(_) | Term::Local(_) | Term::Param(_)) {
            if let Some(key) = self.keys.intern(target) {
                self.cur.shifts.push(Shift { key, step, kind });
            }
        }
    }

    /// `target = base * k + c` (`k >= 1`, `c >= 0`): the solver bounds
    /// `target >= base + c >= 0` once it proves the base non-negative and the
    /// product inside the target's type — the sift-child `l = 2*i + 1`.
    fn record_product(&mut self, target: Term, target_kind: Option<IntKind>, rhs: &HirExpr) {
        let Some((base, scale, offset)) = product_operand(rhs, self.receiver) else {
            return;
        };
        // The overflow premise is stated in the target's integer type.
        let Some(kind) = target_kind else {
            return;
        };
        let (Some(target_key), Some(base_key)) = (self.keys.intern(target), self.keys.intern(base))
        else {
            return;
        };
        // `i = 2*i + 1` relates the new value to the old under one key.
        if CoincidentKeys::check(target_key, base_key).is_err() {
            return;
        }
        self.cur.products.push(ProductRec {
            target: target_key,
            base: base_key,
            scale,
            offset,
            kind,
        });
    }

    /// Seed the difference facts `target = rhs` proves onto the node's assume set
    /// (Build only) — delegated to [`super::seed`]. A `target = X & self.<field>`
    /// additionally records a mask-fact the solver bounds once it proves the
    /// field non-negative (Stage 2).
    pub(crate) fn seed(&mut self, target: Term, target_kind: Option<IntKind>, rhs: &HirExpr) {
        if !self.mode.is_build() {
            return;
        }
        seed_assign(
            &mut self.keys,
            &mut self.cur.assume,
            target,
            rhs,
            self.receiver,
        );
        // A construction `v = new C()` seeds `C`'s verified class invariant onto
        // `v`'s place-rooted terms — the fresh instance satisfies it, and (unlike
        // `self`) a following method call on a local is not a self-field barrier,
        // so the fact persists to the access loop that reads `v.data[i]`.
        if let (Some(invariants), Some(place)) = (self.invariants, place_of_binding(target)) {
            if let Some(class) = alloc_class(rhs) {
                if let Some(edges) = invariants.get(&class) {
                    for &(hi, lo, c) in edges {
                        let rel = Rel {
                            hi: place_field(hi, place),
                            lo: place_field(lo, place),
                            c,
                        };
                        if let Some(edge) = to_edge(&mut self.keys, rel) {
                            self.cur.assume.push(edge);
                        }
                    }
                }
            }
        }
        if matches!(target, Term::Local(_) | Term::Param(_)) {
            for mask in mask_operands(rhs, self.receiver) {
                if let (Some(sk), Some(mk)) = (self.keys.intern(target), self.keys.intern(mask)) {
                    self.cur.masks.push(MaskRec { slot: sk, mask: mk });
                }
            }
            // A quotient `target = (base + off) / k` (positive literal `k`): record
            // the dividend so the solver bounds `0 <= target <= base + off` once it
            // proves `base + off >= 0` there — the sift-parent `parent = (i-1)/2 < i`.
            if let Some((base, off)) = quotient_operand(rhs, self.receiver) {
                if let (Some(tk), Some(bk)) = (self.keys.intern(target), self.keys.intern(base)) {
                    self.cur.quotients.push(QuotientRec {
                        target: tk,
                        base: bk,
                        offset: off,
                    });
                }
            }
            self.record_product(target, target_kind, rhs);
            // A minimum or maximum, spelled as a ternary or as a call.
            self.seed_extremum(target, rhs);

            // A genuine rebind `target = <other affine term>` (`i = parent`, `i =
            // size`) — never a self-shift (`i = i - 1`, handled by `shifts`): mark
            // `target` for *elimination* so a bound held only transitively through its
            // old value is composed into a direct edge before the write's kill drops
            // it, instead of the rebind severing the chain and keeping the check.
            if let Some((t, _)) = operand_affine(rhs, self.receiver) {
                if t != target {
                    if let Some(k) = self.keys.intern(target) {
                        self.cur.projects.push(k);
                    }
                }
            }
        }
        // A self-referential `x = x + c` records a shift-fact so the solver moves
        // `x`'s bounds by `c` rather than killing them; a bound re-tightened each
        // round survives the kernel's delayed-widening fixpoint.
        if let Some((t, off)) = operand_affine(rhs, self.receiver) {
            if t == target {
                self.shift(target, target_kind, off);
            }
        }
        // Rebinding a **field** buffer retires its length term; composing it away
        // (not merely forgetting it) is what keeps the bound on `__growTo`'s copy.
        // Field only — projecting a fresh local's length would destroy the alias
        // equality the binding just established.
        if matches!(target, Term::Field(_) | Term::PlaceField(_, _)) {
            if let Some(k) = len_of_target(target).and_then(|t| self.keys.intern(t)) {
                self.cur.projects.push(k);
            }
            // The field itself, for the same reason: killing `cap` without
            // composing it first drops the middle of the rehash copy loop's
            // chain (`oldSlot < oldCap == cap == keys.length`).
            //
            // Not on a self-shift (`self.len = self.len + 1`): `shifts` moves
            // such a bound by the offset instead of killing it, and projecting
            // would compose against a value the shift is about to redefine.
            let shifts_itself =
                operand_affine(rhs, self.receiver).is_some_and(|(t, _)| t == target);
            if !shifts_itself {
                if let Some(k) = self.keys.intern(target) {
                    self.cur.projects.push(k);
                }
            }
        }
    }
}

//! Dominance-based bounds-check elision — stamp `BoundsCheckPolicy::Elided`
//! on an `arr[i]` access whose identical guard already ran earlier on the
//! same straight-line evaluation path.
//!
//! # Pipeline role
//!
//! A read-only analysis (runs after `range`): where the interval pass
//! (`hir_analyses::range`) proves an index fits `[0, N)` and elides the
//! guard outright, this pass targets the *other* redundancy — two textually
//! identical `Checked` accesses to the same static-length receiver and the
//! same index, both of which would re-emit the same `icmp uge idx, N → trap`
//! (`arr[i] = arr[i] + arr[i-1]`, `a[i] op= a[i]`). Codegen CSEs the GEP but
//! re-emits each guard; this pass drops the dominated duplicate's guard by
//! flipping its `BoundsCheckPolicy` to `Elided`. Codegen then reads the
//! stamp at `mem/index/gep.rs` exactly as for the interval pass — no codegen
//! change (CONV-001).
//!
//! # Soundness (paramount)
//!
//! Eliding a guard that is not actually dominated by an identical one is an
//! out-of-bounds read. The pass elides a later access **only** when a
//! *strictly earlier* access on the same unconditional evaluation path has
//! the same base place, the same index, and no reassignment sits between
//! them:
//!
//!   * **Runtime order = walk order.** The traversal descends children in
//!     the exact order codegen evaluates them (for an `Assign` / `Compound`
//!     codegen resolves the target place — and its guard — before the value,
//!     so the target is walked first). A signature only ever enters the
//!     dominator set *after* the access it names has been walked, so a set
//!     member always names an access that runs earlier.
//!   * **Conditional evaluation is a barrier.** Any node whose children are
//!     not all evaluated unconditionally in a fixed order (`&&` / `||` /
//!     `??` / ternary / `match` / call / block / …) clears the dominator set
//!     and re-enters each child as a fresh region — an access under a
//!     conditional never dominates code outside it, and vice versa.
//!   * **Each statement is its own region.** The dominator set is reseeded
//!     empty at every top-level expression, so nothing carries across a
//!     statement boundary (where control flow the walk does not model could
//!     intervene).
//!   * **Reassignment clears the set.** A write to a binding
//!     (`Local`/`Param`) or through a `Field`/`Deref` place — or `&x` — can
//!     change the base pointer or the index value, so it drops every
//!     dominator. An element store (`arr[i] = …`, an `Index` target) changes
//!     neither the base pointer, the index, nor the compile-time length, so
//!     it does not.
//!   * **Static length only.** The receiver must carry a compile-time length
//!     (a static array, or a `Local` `static_buf_count` buffer) — the same
//!     source codegen guards against — so the length is identical at both
//!     accesses. A runtime-length `T[]` is left `Checked`.
//!
//! The pass only ever writes `Elided`, never `Checked`: an un-run pass, or
//! any access it cannot prove dominated, keeps the conservative guard.

use axle_hir::visitor::{walk_hir_expr_mut, HirVisitMut};
use axle_hir::{
    ArithOp, BoundsCheckPolicy, HirExpr, HirExprKind, HirLValue, HirProgram, LocalId, UnaryOp,
};
use axle_sema_kernel::scope::ScopeStack;
use std::collections::HashMap;

/// Entry point — stamp `BoundsCheckPolicy::Elided` on every dominated
/// duplicate index guard across the program's user functions. Skips
/// native / async / carried-template bodies (mirrors `range` /
/// `div_guard`): async frames are rewritten before this phase and native /
/// carried bodies carry no user-authored index accesses to optimise.
pub(crate) fn run(program: &mut HirProgram) {
    for f in program.iter_user_functions_mut() {
        if f.is_async || f.carried_body {
            continue;
        }
        let buf_counts: HashMap<LocalId, u64> = f
            .locals
            .iter()
            .filter_map(|l| l.static_buf_count.map(|n| (l.id, n)))
            .collect();
        let mut pass = DomElision { buf_counts };
        pass.visit_block(&mut f.body);
    }
}

/// Per-function pass state: the const element counts of `Local` buffer
/// receivers (`static_buf_count`), the same source codegen and `range`
/// read for the guard length.
struct DomElision {
    buf_counts: HashMap<LocalId, u64>,
}

/// The dominator set active on the current straight-line evaluation path —
/// a set of `(base, index)` signatures each proven safe by an earlier
/// guard. Wraps the kernel's [`ScopeStack`] as a plain set (`V = ()`, its
/// set-shaped-consumer convention, shared with
/// [`crate::hir_builder::null_scope::NullScope`]). This pass has no
/// lexically-nested scope to shadow: a barrier discards every proof
/// outright rather than restoring an enclosing one, so only the root frame
/// is ever populated and `push`/`pop` play no role here. A fresh
/// [`ScopeStack::new`] opens an empty region (a new statement, or a
/// barrier's subtree re-entering through `visit_expr`); a full
/// clear-on-barrier is `retain(|_, _| false)` — the same
/// drop-every-binding idiom
/// [`crate::hir_builder::bounds::scope::BoundsScope::clear_len_bounds`]
/// uses, and the one that reaches every frame rather than a single key
/// ([`ScopeStack::remove_all`]) or the top frame alone.
type Domset = ScopeStack<Sig, ()>;

impl HirVisitMut for DomElision {
    /// Every top-level expression starts a fresh region: the default
    /// `visit_stmt` / `visit_block` descent hands each statement's direct
    /// expression here, and nothing carries across the boundary. The owned
    /// [`DomElision::process_expr`] threads the dominator set within the tree.
    fn visit_expr(&mut self, expr: &mut HirExpr) {
        let mut seen = Domset::new();
        self.process_expr(&mut seen, expr);
    }
}

impl DomElision {
    /// Walk `expr` in codegen-evaluation order, threading `seen` through the
    /// unconditionally-evaluated spine and stamping a dominated `arr[i]`
    /// guard `Elided`. A node with conditional or unordered children is a
    /// barrier: it clears `seen` and re-enters each child fresh.
    fn process_expr(&mut self, seen: &mut Domset, expr: &mut HirExpr) {
        match &mut expr.kind {
            // Side-effect-free leaves: no children, no reassignment, not a
            // conditional — thread straight through, leaving `seen` intact.
            HirExprKind::Local(_)
            | HirExprKind::Param(_)
            | HirExprKind::Global(_)
            | HirExprKind::SelfExpr
            | HirExprKind::IntLiteral(_)
            | HirExprKind::FloatLiteral(_)
            | HirExprKind::BoolLiteral(_)
            | HirExprKind::CharLiteral(_)
            | HirExprKind::StringLiteral(_)
            | HirExprKind::NullLiteral
            | HirExprKind::ScopedPath { .. }
            | HirExprKind::Lambda(_)
            | HirExprKind::Error => return,
            HirExprKind::Index(i) => {
                self.process_expr(seen, &mut i.receiver);
                self.process_expr(seen, &mut i.idx);
                note_index(&self.buf_counts, seen, &i.receiver, &i.idx, &mut i.check);
                return;
            }
            // Eager binaries evaluate both operands, left then right.
            HirExprKind::ArithBinary(b) => {
                self.process_expr(seen, &mut b.lhs);
                self.process_expr(seen, &mut b.rhs);
                return;
            }
            HirExprKind::CmpBinary(b) => {
                self.process_expr(seen, &mut b.lhs);
                self.process_expr(seen, &mut b.rhs);
                return;
            }
            HirExprKind::BitBinary(b) => {
                self.process_expr(seen, &mut b.lhs);
                self.process_expr(seen, &mut b.rhs);
                return;
            }
            // Single-child, unconditionally-evaluated wrappers.
            HirExprKind::Unary(u) => {
                self.process_expr(seen, &mut u.operand);
                return;
            }
            HirExprKind::Cast(c) => {
                self.process_expr(seen, &mut c.expr);
                return;
            }
            HirExprKind::TupleAccess { base, .. } => {
                self.process_expr(seen, base);
                return;
            }
            // The field load may be null-guarded (`SafeField`), but the
            // receiver is always evaluated, so threading it is sound.
            HirExprKind::Field(f) | HirExprKind::SafeField(f) => {
                self.process_expr(seen, &mut f.receiver);
                return;
            }
            HirExprKind::Deref(inner) => {
                self.process_expr(seen, inner);
                return;
            }
            // Codegen resolves the target place (and its guard) before the
            // value, so walk the target first. A write to a binding or
            // through a `Field`/`Deref` place can change a tracked base or
            // index, so it clears the set; an element store does not.
            HirExprKind::Assign(a) => {
                self.process_lvalue(seen, &mut a.target);
                self.process_expr(seen, &mut a.value);
                if target_invalidates(&a.target) {
                    seen.retain(|_, _| false);
                }
                return;
            }
            HirExprKind::Compound(c) => {
                self.process_lvalue(seen, &mut c.target);
                self.process_expr(seen, &mut c.value);
                if target_invalidates(&c.target) {
                    seen.retain(|_, _| false);
                }
                return;
            }
            HirExprKind::IncDec(d) => {
                self.process_lvalue(seen, &mut d.target);
                if target_invalidates(&d.target) {
                    seen.retain(|_, _| false);
                }
                return;
            }
            // Taking an address opens an invisible write channel.
            HirExprKind::AddrOf(inner) => {
                self.process_expr(seen, inner);
                seen.retain(|_, _| false);
                return;
            }
            _ => {}
        }
        // Barrier: a conditional / call / block / allocation / any node not
        // handled above. Its subtree does not share this straight-line
        // region — drop the dominators and re-enter each child fresh (the
        // default `visit_expr`). `walk_hir_expr_mut` keeps the descent
        // exhaustive, so a new `HirExprKind` still gets visited.
        seen.retain(|_, _| false);
        walk_hir_expr_mut(self, expr);
    }

    /// Walk the receiver / index of an index lvalue in evaluation order and
    /// stamp the write's own guard `Elided` when a dominating access already
    /// covered it. Non-index lvalues thread their receiver only.
    fn process_lvalue(&mut self, seen: &mut Domset, lv: &mut HirLValue) {
        match lv {
            HirLValue::Index {
                receiver,
                idx,
                check,
                ..
            } => {
                self.process_expr(seen, receiver);
                self.process_expr(seen, idx);
                note_index(&self.buf_counts, seen, receiver, idx, check);
            }
            HirLValue::Field { receiver, .. } => self.process_expr(seen, receiver),
            HirLValue::Deref(inner) => self.process_expr(seen, inner),
            HirLValue::Local(_) | HirLValue::Param(_) | HirLValue::Error => {}
        }
    }
}

/// Record an `arr[i]` access in the dominator set, or elide its guard when
/// an identical access already dominates it. Only participates when the
/// receiver has a compile-time length (so the guard length is the same at
/// both sites) and both the base place and the index reduce to a stable
/// signature. A first occurrence is inserted and left as-is; a later
/// `Checked` duplicate is flipped to `Elided` (an already-`Elided` first
/// occurrence is a proven-safe dominator and still covers the duplicate).
fn note_index(
    buf_counts: &HashMap<LocalId, u64>,
    seen: &mut Domset,
    receiver: &HirExpr,
    idx: &HirExpr,
    check: &mut BoundsCheckPolicy,
) {
    if !receiver_has_const_len(receiver, buf_counts) {
        return;
    }
    let (Some(base), Some(index)) = (base_of(receiver), idx_of(idx)) else {
        return;
    };
    let sig = Sig { base, index };
    if seen.contains(&sig) {
        if matches!(*check, BoundsCheckPolicy::Checked) {
            *check = BoundsCheckPolicy::Elided;
        }
    } else {
        seen.insert(sig, ());
    }
}

/// `true` when codegen guards `receiver` against a compile-time length —
/// mirrors codegen's `compute_index_gep` length source and
/// `hir_analyses::range::receiver_static_len`: a static-array element count
/// (peeling pointer wrappers), else a `Local` receiver's const
/// `static_buf_count`. A runtime-length `T[]` returns `false`.
fn receiver_has_const_len(receiver: &HirExpr, buf_counts: &HashMap<LocalId, u64>) -> bool {
    if receiver
        .ty
        .peel_array()
        .filter(|t| t.is_static_array())
        .is_some()
    {
        return true;
    }
    matches!(&receiver.kind, HirExprKind::Local(id) if buf_counts.contains_key(id))
}

/// `true` when a write to `lv` can change a tracked base pointer or index
/// value. A binding write (`Local`/`Param`) or a store through a
/// `Field`/`Deref` place invalidates; an `Index` element store does not
/// (base pointer, index, and const length all unchanged).
fn target_invalidates(lv: &HirLValue) -> bool {
    matches!(
        lv,
        HirLValue::Local(_) | HirLValue::Param(_) | HirLValue::Field { .. } | HirLValue::Deref(_)
    )
}

/// A dominated-guard signature: an addressable base place plus a stable
/// index expression. Two accesses share a signature only when codegen
/// resolves the same base pointer and the same index value.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct Sig {
    base: Base,
    index: Idx,
}

/// The addressable base of an index receiver — a binding, `self`, or a
/// field projection of one. `SafeField` is excluded: a null-guarded
/// receiver need not resolve to the same pointer.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
enum Base {
    Local(u32),
    Param(u32),
    SelfExpr,
    Field {
        origin: u32,
        index: u32,
        recv: Box<Base>,
    },
}

/// A stable index expression — pure reads and arithmetic over bindings and
/// literals. Any impure or unmodelled shape (a call, a nested store) yields
/// `None` and is never tracked, so a signature's value cannot shift between
/// two accesses that share it (barring a reassignment, which clears the set).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
enum Idx {
    Lit(i64),
    Local(u32),
    Param(u32),
    Neg(Box<Idx>),
    Arith {
        op: ArithOp,
        lhs: Box<Idx>,
        rhs: Box<Idx>,
    },
}

/// Reduce an index receiver to its base place, or `None` when it is not a
/// pure addressable projection.
fn base_of(e: &HirExpr) -> Option<Base> {
    match &e.kind {
        HirExprKind::Local(id) => Some(Base::Local(id.0)),
        HirExprKind::Param(id) => Some(Base::Param(id.0)),
        HirExprKind::SelfExpr => Some(Base::SelfExpr),
        HirExprKind::Field(f) => base_of(&f.receiver).map(|recv| Base::Field {
            origin: f.origin.0,
            index: f.index,
            recv: Box::new(recv),
        }),
        _ => None,
    }
}

/// Reduce an index expression to a stable signature, or `None` when it
/// reads through anything the pass cannot prove side-effect-free.
fn idx_of(e: &HirExpr) -> Option<Idx> {
    match &e.kind {
        HirExprKind::IntLiteral(n) => Some(Idx::Lit(*n)),
        HirExprKind::Local(id) => Some(Idx::Local(id.0)),
        HirExprKind::Param(id) => Some(Idx::Param(id.0)),
        HirExprKind::Unary(u) if matches!(u.op, UnaryOp::Neg) => {
            idx_of(&u.operand).map(|x| Idx::Neg(Box::new(x)))
        }
        HirExprKind::ArithBinary(b) => {
            let lhs = idx_of(&b.lhs)?;
            let rhs = idx_of(&b.rhs)?;
            Some(Idx::Arith {
                op: b.op,
                lhs: Box::new(lhs),
                rhs: Box::new(rhs),
            })
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axle_diagnostics::Span;
    use axle_hir::{
        ArraySize, HirArithBinary, HirAssignExpr, HirIndexExpr, HirNodeId, HirType,
        ScalarSignedness,
    };

    fn node(ty: HirType, kind: HirExprKind) -> HirExpr {
        HirExpr::new(HirNodeId::new(0), Span::dummy(), ty, kind)
    }

    fn static_arr_ty() -> HirType {
        HirType::Array {
            elem: Box::new(HirType::I32),
            size: ArraySize::Static(4),
        }
    }

    fn dyn_arr_ty() -> HirType {
        HirType::Array {
            elem: Box::new(HirType::I32),
            size: ArraySize::Dynamic,
        }
    }

    /// `Local(id)` typed as `ty` — an array binding when `ty` is an array,
    /// else a scalar index read.
    fn local(id: u32, ty: HirType) -> HirExpr {
        node(ty, HirExprKind::Local(LocalId::new(id)))
    }

    /// `arr[idx]` with a fresh `Checked` guard.
    fn index(recv: HirExpr, idx: HirExpr) -> HirExpr {
        let elem = HirType::I32;
        node(
            elem,
            HirExprKind::Index(HirIndexExpr {
                receiver: Box::new(recv),
                idx: Box::new(idx),
                idx_signedness: axle_hir::IndexSignedness::default(),
                check: BoundsCheckPolicy::Checked,
                len_source: axle_hir::HirLenSource::Unknown,
            }),
        )
    }

    fn add(lhs: HirExpr, rhs: HirExpr) -> HirExpr {
        node(
            HirType::I32,
            HirExprKind::ArithBinary(HirArithBinary {
                op: ArithOp::Add,
                lhs: Box::new(lhs),
                rhs: Box::new(rhs),
                unified_ty: HirType::I32,
                signedness: ScalarSignedness::Signed,
            }),
        )
    }

    fn run_on(expr: &mut HirExpr) {
        let mut pass = DomElision {
            buf_counts: HashMap::new(),
        };
        pass.visit_expr(expr);
    }

    /// Read the `check` of an `Index` expression (panics in a test if the
    /// shape is wrong — a test panic is the assertion, CONV-033).
    fn check_of(e: &HirExpr) -> BoundsCheckPolicy {
        match &e.kind {
            HirExprKind::Index(i) => i.check,
            _ => panic!("expected Index, got {:?}", e.kind),
        }
    }

    /// Direct adapter-level lock on the `Domset` = `ScopeStack<Sig, ()>`
    /// mapping, independent of the full HIR walk: a proof inserted, then
    /// the barrier's full clear (`retain(|_, _| false)`), must be gone. A
    /// missed clear here is the out-of-bounds hazard the whole pass exists
    /// to avoid.
    #[test]
    fn test_domset_barrier_clear_drops_established_proof() {
        let sig = Sig {
            base: Base::Local(0),
            index: Idx::Local(1),
        };
        let mut seen = Domset::new();
        seen.insert(sig.clone(), ());
        assert!(
            seen.contains(&sig),
            "the proof is visible before the barrier"
        );
        seen.retain(|_, _| false);
        assert!(
            !seen.contains(&sig),
            "the barrier clear must drop the proof entirely"
        );
    }

    /// This pass never pushes a nested scope (no lexical nesting to
    /// shadow — see [`Domset`]), but the clear-on-barrier must stay sound
    /// even if a frame were ever pushed: `retain` sweeps every frame,
    /// unlike a top-frame-only clear that would leave a stale outer proof
    /// live — the exact shape of a missed-invalidation out-of-bounds read.
    #[test]
    fn test_domset_barrier_clear_reaches_an_outer_frame_too() {
        let outer = Sig {
            base: Base::Local(0),
            index: Idx::Local(1),
        };
        let inner = Sig {
            base: Base::Local(2),
            index: Idx::Local(3),
        };
        let mut seen = Domset::new();
        seen.insert(outer.clone(), ());
        seen.push();
        seen.insert(inner.clone(), ());
        seen.retain(|_, _| false);
        assert!(
            !seen.contains(&outer),
            "an outer-frame proof must not survive the clear"
        );
        assert!(
            !seen.contains(&inner),
            "the inner-frame proof must not survive the clear either"
        );
    }

    #[test]
    fn test_dom_elision_duplicate_read_second_is_elided() {
        // `arr[i] + arr[i]` — the second, dominated read drops its guard.
        let a = || local(0, static_arr_ty());
        let i = || local(1, HirType::I32);
        let mut e = add(index(a(), i()), index(a(), i()));
        run_on(&mut e);
        let HirExprKind::ArithBinary(b) = &e.kind else {
            panic!("expected ArithBinary");
        };
        assert_eq!(
            check_of(&b.lhs),
            BoundsCheckPolicy::Checked,
            "the dominating first read keeps its guard"
        );
        assert_eq!(
            check_of(&b.rhs),
            BoundsCheckPolicy::Elided,
            "the dominated second read is elided"
        );
    }

    #[test]
    fn test_dom_elision_write_dominates_rhs_read() {
        // `arr[i] = arr[i]` — codegen resolves the target place (guard)
        // before the value, so the RHS read is dominated and elided; the
        // write keeps its guard.
        let a = || local(0, static_arr_ty());
        let i = || local(1, HirType::I32);
        let target = HirLValue::Index {
            receiver: Box::new(a()),
            idx: Box::new(i()),
            idx_signedness: axle_hir::IndexSignedness::default(),
            check: BoundsCheckPolicy::Checked,
            len_source: axle_hir::HirLenSource::Unknown,
        };
        let mut e = node(
            static_arr_ty(),
            HirExprKind::Assign(HirAssignExpr {
                target,
                value: Box::new(index(a(), i())),
            }),
        );
        run_on(&mut e);
        let HirExprKind::Assign(asg) = &e.kind else {
            panic!("expected Assign");
        };
        let HirLValue::Index { check, .. } = &asg.target else {
            panic!("expected Index target");
        };
        assert_eq!(
            *check,
            BoundsCheckPolicy::Checked,
            "the write's own guard (runtime-first) stays"
        );
        assert_eq!(
            check_of(&asg.value),
            BoundsCheckPolicy::Elided,
            "the dominated RHS read is elided"
        );
    }

    #[test]
    fn test_dom_elision_index_reassigned_between_stays_checked() {
        // `arr[i] + ((i = 0) + arr[i])` — the reassignment of `i` between the
        // two reads clears the dominator set, so the second read must keep
        // its guard (its index value changed).
        let a = || local(0, static_arr_ty());
        let i = || local(1, HirType::I32);
        let reassign_i = node(
            HirType::I32,
            HirExprKind::Assign(HirAssignExpr {
                target: HirLValue::Local(LocalId::new(1)),
                value: Box::new(node(HirType::I32, HirExprKind::IntLiteral(0))),
            }),
        );
        let mut e = add(index(a(), i()), add(reassign_i, index(a(), i())));
        run_on(&mut e);
        let HirExprKind::ArithBinary(outer) = &e.kind else {
            panic!("expected ArithBinary");
        };
        assert_eq!(
            check_of(&outer.lhs),
            BoundsCheckPolicy::Checked,
            "first read keeps its guard"
        );
        let HirExprKind::ArithBinary(inner) = &outer.rhs.kind else {
            panic!("expected inner ArithBinary");
        };
        assert_eq!(
            check_of(&inner.rhs),
            BoundsCheckPolicy::Checked,
            "the read after `i = 0` must NOT be elided"
        );
    }

    #[test]
    fn test_dom_elision_distinct_arrays_stay_checked() {
        // `a[i] + b[i]` — different base bindings, no domination.
        let a = local(0, static_arr_ty());
        let b = local(2, static_arr_ty());
        let i = || local(1, HirType::I32);
        let mut e = add(index(a, i()), index(b, i()));
        run_on(&mut e);
        let HirExprKind::ArithBinary(bin) = &e.kind else {
            panic!("expected ArithBinary");
        };
        assert_eq!(check_of(&bin.lhs), BoundsCheckPolicy::Checked);
        assert_eq!(
            check_of(&bin.rhs),
            BoundsCheckPolicy::Checked,
            "a different array is a different guard length — never elide"
        );
    }

    #[test]
    fn test_dom_elision_dynamic_receiver_stays_checked() {
        // `arr[i] + arr[i]` on a runtime-length `T[]` — no compile-time
        // length, so the pass leaves both `Checked` (codegen guards against
        // the header length, which this pass does not reason about).
        let a = || local(0, dyn_arr_ty());
        let i = || local(1, HirType::I32);
        let mut e = add(index(a(), i()), index(a(), i()));
        run_on(&mut e);
        let HirExprKind::ArithBinary(bin) = &e.kind else {
            panic!("expected ArithBinary");
        };
        assert_eq!(check_of(&bin.lhs), BoundsCheckPolicy::Checked);
        assert_eq!(check_of(&bin.rhs), BoundsCheckPolicy::Checked);
    }

    #[test]
    fn test_dom_elision_conditional_read_does_not_dominate() {
        // `(cond ? arr[i] : 0) ... arr[i]` via a ternary barrier: the read
        // inside the ternary is conditional and must not dominate a later
        // unconditional read. Modelled as `Ternary` then `arr[i]` under an
        // `add`; the ternary is a barrier that clears the set.
        use axle_hir::HirConditional;
        let a = || local(0, static_arr_ty());
        let i = || local(1, HirType::I32);
        let ternary = node(
            HirType::I32,
            HirExprKind::Ternary(HirConditional {
                cond: Box::new(node(HirType::Bool, HirExprKind::BoolLiteral(true))),
                then_expr: Box::new(index(a(), i())),
                else_expr: Box::new(node(HirType::I32, HirExprKind::IntLiteral(0))),
            }),
        );
        let mut e = add(ternary, index(a(), i()));
        run_on(&mut e);
        let HirExprKind::ArithBinary(bin) = &e.kind else {
            panic!("expected ArithBinary");
        };
        assert_eq!(
            check_of(&bin.rhs),
            BoundsCheckPolicy::Checked,
            "a read after a conditional read is not dominated by it"
        );
    }
}

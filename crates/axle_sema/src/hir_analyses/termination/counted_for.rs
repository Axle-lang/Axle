//! The counted-`for` termination proof — the one loop shape
//! [`super`] can prove makes forward progress.
//!
//! Entry: one [`HirForLoopStmt`] header plus the set of address-taken
//! scalar roots of the enclosing body. Exit: `true` only when the loop
//! is a **proven-bounded counted `for`**:
//!
//!   * counted `for (let i = init; i < bound; i = i + 1)` — the
//!     induction is loop-owned (declared in `init`), advances by exactly
//!     ±1 toward a loop-invariant `bound` with a **strict** comparison.
//!     `i` therefore reaches `bound` before the type width can wrap
//!     (`bound` is representable, so `i == bound` never overflows), and
//!     the loop terminates.
//!   * strictly `<` paired with `+1`, or strictly `>` paired with `-1`,
//!     only — `<=` is rejected (a bound at the type maximum would let
//!     `i` wrap past it and spin forever, the wrapping-arithmetic hazard
//!     the value-range analyses guard against). The unit step may be
//!     written `i++`, `i += 1`, or `i = i + 1` (and the `--` / `-1`
//!     mirrors).
//!
//! Every answer is one-sided: `false` only forfeits an optimisation,
//! `true` is a claim codegen turns into `mustprogress`.

use std::collections::HashSet;

use axle_hir::visitor::{walk_hir_expr, HirVisit};
use axle_hir::{
    ArithOp, CmpOp, CompoundOp, HirBlock, HirExpr, HirExprKind, HirForLoopStmt, HirLValue,
    IncDecOp, LocalId, ParamId,
};

/// A scalar binding root — the only lvalues whose whole value a plain
/// `x = …` / `x++` rebinds. `Field` / `Index` / `Deref` writes reach
/// *through* a pointer and never rebind an integer induction / bound, so
/// they are irrelevant to the counted-loop proof.
#[derive(PartialEq, Eq, Hash, Clone, Copy)]
pub(super) enum Root {
    Local(LocalId),
    Param(ParamId),
}

fn lvalue_root(lv: &HirLValue) -> Option<Root> {
    match lv {
        HirLValue::Local(id) => Some(Root::Local(*id)),
        HirLValue::Param(id) => Some(Root::Param(*id)),
        _ => None,
    }
}

/// Loop-direction of a counted `for`: the sign of its unit step.
#[derive(PartialEq, Eq, Clone, Copy)]
enum Dir {
    Up,
    Down,
}

/// `true` when `fl` is a counted `for` proven to terminate: a loop-owned
/// induction stepped by exactly ±1 toward a loop-invariant bound under a
/// strict comparison. See the module `//!` for the soundness argument.
pub(super) fn is_bounded_counted_for(fl: &HirForLoopStmt, addr_taken: &HashSet<Root>) -> bool {
    let Some(iv) = induction_local(fl) else {
        return false;
    };
    // A taken address opens a store channel this structural check cannot
    // follow — a body call could rebind `i` through the pointer.
    if addr_taken.contains(&Root::Local(iv)) {
        return false;
    }
    let Some((dir, bound)) = condition_dir_and_bound(fl, iv) else {
        return false;
    };
    if !update_is_unit_step(fl, iv, dir) {
        return false;
    }
    let written = collect_written_roots(&fl.body);
    // The induction must advance only through the header update, and the
    // bound must not move under the loop, or monotone progress is lost.
    !written.contains(&Root::Local(iv)) && bound_is_invariant(bound, addr_taken, &written)
}

/// The loop-owned induction local: `for (let i = …; …)`. A header that
/// reuses an enclosing binding (`for (i = 0; …)`) or omits `init` is
/// refused — its induction is not provably confined to the loop.
fn induction_local(fl: &HirForLoopStmt) -> Option<LocalId> {
    let init = fl.init.as_ref()?;
    match &init.kind {
        axle_hir::HirStmtKind::VariableDecl(vd) => Some(vd.local),
        _ => None,
    }
}

/// The loop direction and bound expression when the condition is a strict
/// `i < bound` (`Up`) or `i > bound` (`Down`) with `i` the induction on
/// the left. `<=` / `>=` are refused: a bound at the type extremum would
/// wrap past it and never falsify the guard.
fn condition_dir_and_bound(fl: &HirForLoopStmt, iv: LocalId) -> Option<(Dir, &HirExpr)> {
    let cond = fl.condition.as_ref()?;
    let HirExprKind::CmpBinary(cb) = &cond.kind else {
        return None;
    };
    if !matches!(&cb.lhs.kind, HirExprKind::Local(l) if *l == iv) {
        return None;
    }
    match cb.op {
        CmpOp::Less => Some((Dir::Up, &cb.rhs)),
        CmpOp::Greater => Some((Dir::Down, &cb.rhs)),
        _ => None,
    }
}

/// `true` when the header update advances `iv` by exactly +1 (`Up`) or
/// −1 (`Down`) and touches nothing else. Accepts `i++` / `i += 1` /
/// `i = i + 1` (and the decrement mirrors).
fn update_is_unit_step(fl: &HirForLoopStmt, iv: LocalId, dir: Dir) -> bool {
    let Some(update) = fl.update.as_ref() else {
        return false;
    };
    match &update.kind {
        HirExprKind::IncDec(d) => targets_local(&d.target, iv) && incdec_matches(d.op, dir),
        HirExprKind::Compound(c) => {
            targets_local(&c.target, iv)
                && matches!(
                    (c.op, dir),
                    (CompoundOp::Arith(ArithOp::Add), Dir::Up)
                        | (CompoundOp::Arith(ArithOp::Sub), Dir::Down)
                )
                && is_int_one(&c.value)
        }
        HirExprKind::Assign(a) => {
            targets_local(&a.target, iv) && assign_is_unit_step(&a.value, iv, dir)
        }
        _ => false,
    }
}

fn targets_local(lv: &HirLValue, iv: LocalId) -> bool {
    matches!(lv, HirLValue::Local(l) if *l == iv)
}

fn incdec_matches(op: IncDecOp, dir: Dir) -> bool {
    match dir {
        Dir::Up => matches!(op, IncDecOp::PreInc | IncDecOp::PostInc),
        Dir::Down => matches!(op, IncDecOp::PreDec | IncDecOp::PostDec),
    }
}

fn is_int_one(e: &HirExpr) -> bool {
    e.as_int_literal() == Some(1)
}

/// `i = i + 1` (`Up`) or `i = i - 1` (`Down`), with `i` the induction.
/// `Add` is commutative so `1 + i` is accepted; `Sub` is not, so only
/// `i - 1` counts (`1 - i` would flip direction).
fn assign_is_unit_step(value: &HirExpr, iv: LocalId, dir: Dir) -> bool {
    let HirExprKind::ArithBinary(b) = &value.kind else {
        return false;
    };
    let lhs_iv = matches!(&b.lhs.kind, HirExprKind::Local(l) if *l == iv);
    let rhs_iv = matches!(&b.rhs.kind, HirExprKind::Local(l) if *l == iv);
    match (b.op, dir) {
        (ArithOp::Add, Dir::Up) => (lhs_iv && is_int_one(&b.rhs)) || (rhs_iv && is_int_one(&b.lhs)),
        (ArithOp::Sub, Dir::Down) => lhs_iv && is_int_one(&b.rhs),
        _ => false,
    }
}

/// `true` when the bound cannot move while the loop runs: a literal, or a
/// scalar binding that is neither address-taken nor rebound in the body.
/// A moving bound (`for (…; i < n; …) { n = n + 1; }`) would outrun the
/// induction and never terminate.
fn bound_is_invariant(
    bound: &HirExpr,
    addr_taken: &HashSet<Root>,
    written: &HashSet<Root>,
) -> bool {
    match &bound.kind {
        HirExprKind::IntLiteral(_) => true,
        HirExprKind::Local(_) | HirExprKind::Param(_) => {
            let root = match &bound.kind {
                HirExprKind::Local(l) => Root::Local(*l),
                HirExprKind::Param(p) => Root::Param(*p),
                _ => return false,
            };
            !addr_taken.contains(&root) && !written.contains(&root)
        }
        _ => false,
    }
}

/// Every scalar binding whose address is taken anywhere in `body`.
pub(super) fn collect_addr_taken(body: &HirBlock) -> HashSet<Root> {
    let mut c = AddrCollector {
        roots: HashSet::new(),
    };
    c.visit_block(body);
    c.roots
}

struct AddrCollector {
    roots: HashSet<Root>,
}

impl HirVisit for AddrCollector {
    fn visit_expr(&mut self, expr: &HirExpr) {
        if let HirExprKind::AddrOf(inner) = &expr.kind {
            match &inner.kind {
                HirExprKind::Local(id) => {
                    self.roots.insert(Root::Local(*id));
                }
                HirExprKind::Param(id) => {
                    self.roots.insert(Root::Param(*id));
                }
                _ => {}
            }
        }
        walk_hir_expr(self, expr);
    }
}

/// Every scalar binding directly rebound (`x = …` / `x += …` / `x++`)
/// anywhere in `body`. Writes *through* a `Field` / `Index` lvalue root
/// are ignored — they cannot rebind an integer induction / bound.
fn collect_written_roots(body: &HirBlock) -> HashSet<Root> {
    let mut c = WriteCollector {
        roots: HashSet::new(),
    };
    c.visit_block(body);
    c.roots
}

struct WriteCollector {
    roots: HashSet<Root>,
}

impl HirVisit for WriteCollector {
    fn visit_expr(&mut self, expr: &HirExpr) {
        if let Some(lv) = expr.lvalue_write_target() {
            if let Some(root) = lvalue_root(lv) {
                self.roots.insert(root);
            }
        }
        walk_hir_expr(self, expr);
    }
}

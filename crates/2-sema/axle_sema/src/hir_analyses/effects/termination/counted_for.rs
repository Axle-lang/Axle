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
    CmpOp, HirBlock, HirExpr, HirExprKind, HirForLoopStmt, HirLValue, HirStmtKind, LocalId, ParamId,
};

use axle_hir_facts::loops::counted::step_delta;
use axle_hir_facts::place::addr_taken;

/// A scalar binding root — the only lvalues whose whole value a plain
/// `x = …` / `x++` rebinds. `Field` / `Index` / `Deref` writes reach
/// *through* a pointer and never rebind an integer induction / bound, so
/// they are irrelevant to the counted-loop proof.
#[derive(PartialEq, Eq, Hash, Clone, Copy)]
pub(super) enum Root {
    Local(LocalId),
    Param(ParamId),
}

impl Root {
    /// The binding a bare `Local` / `Param` read names.
    fn of_value(expr: &HirExpr) -> Option<Self> {
        if let HirExprKind::Local(l) = &expr.kind {
            return Some(Self::Local(*l));
        }
        if let HirExprKind::Param(p) = &expr.kind {
            return Some(Self::Param(*p));
        }
        None
    }
}

fn lvalue_root(lv: &HirLValue) -> Option<Root> {
    match lv {
        HirLValue::Local(id) => Some(Root::Local(*id)),
        HirLValue::Param(id) => Some(Root::Param(*id)),
        HirLValue::Field { .. }
        | HirLValue::Index { .. }
        | HirLValue::Deref(_)
        | HirLValue::Error => None,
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
    let HirStmtKind::VariableDecl(vd) = &init.kind else {
        return None;
    };
    Some(vd.local)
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
        CmpOp::Eq | CmpOp::NotEq | CmpOp::LessEq | CmpOp::GreaterEq => None,
    }
}

/// `true` when the header update advances `iv` by exactly +1 (`Up`) or
/// −1 (`Down`), read by the one step reader the loop facts share
/// ([`step_delta`]): `i++` / `i += 1` / `i = i + 1` / `i = 1 + i` and the
/// decrement mirrors, never `i = 1 - i`.
fn update_is_unit_step(fl: &HirForLoopStmt, iv: LocalId, dir: Dir) -> bool {
    let unit = match dir {
        Dir::Up => 1,
        Dir::Down => -1,
    };
    fl.update
        .as_ref()
        .is_some_and(|update| step_delta(update, iv) == Some(unit))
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
    if matches!(bound.kind, HirExprKind::IntLiteral(_)) {
        return true;
    }
    Root::of_value(bound)
        .is_some_and(|root| !addr_taken.contains(&root) && !written.contains(&root))
}

/// Every scalar binding whose address is taken anywhere in `body`, in this
/// module's [`Root`] vocabulary.
///
/// The walk itself is [`axle_hir_facts::place::addr_taken`]'s: a store through
/// a handed-out address rebinds a scalar with no syntactic assignment, and the
/// set of bindings that can happen to is one question with one answer. What
/// stays here is the projection onto `Root`, which is this proof's own
/// vocabulary and nobody else's.
pub(super) fn collect_addr_taken(body: &HirBlock) -> HashSet<Root> {
    let taken = addr_taken::collect(body);
    taken
        .locals
        .into_iter()
        .map(Root::Local)
        .chain(taken.params.into_iter().map(Root::Param))
        .collect()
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

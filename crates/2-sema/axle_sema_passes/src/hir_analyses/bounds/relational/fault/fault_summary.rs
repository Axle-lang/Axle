//! General fault-guard extraction for conditional-fault elision.
//!
//! A function *faults* — returns `null`, `throw`s, or gives up with a constant
//! result — only when a **relational guard** holds, when its body opens with a
//! guard clause `if (P) { return null }` / `if (P) { throw … }` /
//! `if (P) { return false }`. This module extracts that guard `P` per function,
//! as the exact condition a caller can later discharge (prove false) to elide
//! the fault. **Nothing here is container-specific**: it is a property of *any*
//! function's leading control flow — `ArrayList.get`'s `index ∉ [0, len)`, a
//! `Matrix.at`'s out-of-range, a user `RingBuffer.peek`'s `count == 0`. The
//! recognition keys on the fault-guard *shape*, never a class or method name.

use std::collections::HashMap;

use axle_hir_core::ids::FunctionId;
use axle_hir_core::ty::HirType;

use axle_hir::expr::{HirExpr, HirExprKind};
use axle_hir::program::{HirFunction, HirProgram};
use axle_hir::stmt::{HirBlock, HirStmtKind};

/// The relational guards under which a function faults. A guard is the condition
/// of a **leading** `if (P) { fault }` clause; `None` means the function has no
/// such clause on that fault channel (it never faults that way, or faults
/// unconditionally / deep in the body — not summarised, so never elided).
#[derive(Clone, Default, Debug)]
pub(crate) struct FaultSummary {
    /// `P` where the body opens `if (P) { return null }` and the function
    /// returns `T | null`. Proving `¬P` at a call ⟹ the result is non-null.
    pub(crate) null_guard: Option<HirExpr>,
    /// `P` where the body opens `if (P) { throw … }`. Proving `¬P` at a call ⟹
    /// the call cannot throw that exception.
    pub(crate) throw_guard: Option<HirExpr>,
    /// `P` where the body opens `if (P) { return <constant> }` (or a bare
    /// `return`) — a fault the caller can only see through the returned value.
    /// Proving `¬P` at a call whose result is discarded drops the guard with
    /// nothing observable lost; a call whose result is read keeps it, which is the
    /// consumer's statement-context gate, not this extraction's.
    pub(crate) silent_guard: Option<HirExpr>,
}

impl FaultSummary {
    pub(crate) fn is_empty(&self) -> bool {
        !self.has_reported_guard() && self.silent_guard.is_none()
    }

    /// The function reports its fault — by `null` or by `throw`.
    fn has_reported_guard(&self) -> bool {
        self.null_guard.is_some() || self.throw_guard.is_some()
    }
}

/// A [`FaultSummary`] for every user function that opens with a fault-guard
/// clause. Functions with none are absent.
pub(crate) fn fault_summaries(program: &HirProgram) -> HashMap<FunctionId, FaultSummary> {
    let mut out = HashMap::new();
    for f in program.iter_user_functions() {
        let s = summarise(f);
        if !s.is_empty() {
            out.insert(f.id, s);
        }
    }
    out
}

/// Extract the fault guard from `f`'s leading statement, if it is a guard clause
/// whose then-block does **nothing but** fault (so the condition is the *exact*
/// fault relation, not an over-approximation).
fn summarise(f: &HirFunction) -> FaultSummary {
    let mut s = FaultSummary::default();
    let Some(HirStmtKind::If(iff)) = f.body.stmts.first().map(|st| &st.kind) else {
        return s;
    };
    if matches!(f.return_type, HirType::Nullable(_)) && returns_only_null(&iff.then_block) {
        s.null_guard = Some(iff.condition.clone());
    }
    if throws_only(&iff.then_block) {
        s.throw_guard = Some(iff.condition.clone());
    }
    if returns_only_constant(&iff.then_block) {
        s.silent_guard = Some(iff.condition.clone());
    }
    s
}

/// The condition node of `f`'s leading fault-guard clause, on either channel.
///
/// The same recognition [`summarise`] performs, reduced to the one question a
/// consumer that does not need the relation itself can ask: *is this `if` the
/// clause on which the function faults?* `hir_analyses::cold_fn` weights its
/// arm cold on that answer — a fault path is cold whether it spells the fault
/// `throw` or `return null`, and reading the guard off here is what keeps the
/// two from disagreeing about which clause that is.
pub(crate) fn leading_fault_guard(f: &HirFunction) -> Option<axle_hir_core::ids::HirNodeId> {
    // Every channel reads the same leading `if`, so a summary with a reported
    // guard identifies exactly one condition node. A silent guard is left out:
    // `if (x < 0) { return false; }` is as often an ordinary predicate as a fault,
    // and weighing its arm cold would misdirect the layout.
    let HirStmtKind::If(iff) = &f.body.stmts.first()?.kind else {
        return None;
    };
    summarise(f)
        .has_reported_guard()
        .then_some(iff.condition.id)
}

/// `true` when `block` does nothing but `return null` — a single `return null`
/// statement, or a bare `null` block-tail.
fn returns_only_null(block: &HirBlock) -> bool {
    match (block.stmts.as_slice(), &block.result) {
        ([stmt], None) => {
            matches!(&stmt.kind, HirStmtKind::Return(Some(e)) if is_null(e))
        }
        ([], Some(e)) => is_null(e),
        _ => false,
    }
}

/// `true` when `block` does nothing but `throw …`.
fn throws_only(block: &HirBlock) -> bool {
    block.result.is_none()
        && matches!(block.stmts.as_slice(), [stmt] if matches!(&stmt.kind, HirStmtKind::Throw(_)))
}

/// `true` when `block` does nothing but `return <literal>` or a bare `return`.
/// A computed value is refused: it could read state the fault path must keep.
fn returns_only_constant(block: &HirBlock) -> bool {
    match (block.stmts.as_slice(), &block.result) {
        ([stmt], None) => match &stmt.kind {
            HirStmtKind::Return(None) => true,
            HirStmtKind::Return(Some(e)) => is_literal(e),
            _ => false,
        },
        ([], Some(e)) => is_literal(e),
        _ => false,
    }
}

fn is_literal(e: &HirExpr) -> bool {
    matches!(
        e.kind,
        HirExprKind::BoolLiteral(_) | HirExprKind::IntLiteral(_)
    )
}

/// `true` for the `null` literal, read through the lift a return into a tagged
/// `T | null` wraps it in: the wrap changes how the value is carried, not what
/// it is.
fn is_null(e: &HirExpr) -> bool {
    matches!(e.peel_nullable_wrap().kind, HirExprKind::NullLiteral)
}

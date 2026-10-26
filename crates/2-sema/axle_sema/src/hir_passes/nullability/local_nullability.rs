//! Stamp [`HirLocal::nullability`] and `Capture::nullability`: whether a
//! binding can hold a null its type denies (`let x = cells[i]` over an
//! unwritten `malloc<Shared<T>>(n)` slot). Runs before `refcount_balance`; the
//! refcount nodes, `drop_insertion` and `load_abi_attrs` read the stamp.
//!
//! `NonNull` only when every value the local can hold traces to a producer
//! [`holds_non_null`] trusts; anything else (no initialiser, compound write,
//! `&x`, a borrowing capture, a non-`let` binder) is `MaybeNull`. A parameter
//! is one of those producers when every call site proves its argument
//! ([`super::param_nullability`]), and its `nullability` is stamped here too.
//! A by-value capture copies the value and cannot write it back, so it leaves
//! the proof alone and the capture inherits it. A function's
//! `return_nullability` is the same question asked of every value it returns.
//! A wrong `MaybeNull` costs a compare, a wrong `NonNull` a store through a
//! null header.

use std::collections::{HashMap, HashSet};

use axle_hir::visitor::{
    walk_hir_block, walk_hir_expr, walk_hir_expr_mut, walk_hir_stmt, HirVisit, HirVisitMut,
};
use axle_hir::{
    CaptureMode, CaptureSource, ExprWrite, HirBlock, HirExpr, HirExprKind, HirFunction, HirLValue,
    HirProgram, HirStmt, HirStmtKind, LocalId, ParamId, PointerNullability,
};

use axle_sema_kernel::dataflow;

use super::param_nullability;

/// Stamp every local of every function, and every closure capture it builds.
pub fn run(program: &mut HirProgram) {
    let slots = param_nullability::proven_params(program);
    for f in &mut program.functions {
        let params = param_nullability::params_of(f, &slots);
        for p in &mut f.params {
            p.set_nullability(if params.contains(&p.id) {
                PointerNullability::NonNull
            } else {
                PointerNullability::MaybeNull
            });
        }
        stamp_function(f, &params);
    }
}

fn stamp_function(f: &mut HirFunction, params: &HashSet<ParamId>) {
    let proven = non_null_locals(&f.body, params);
    for local in &mut f.locals {
        local.set_nullability(if proven.contains(&local.id) {
            PointerNullability::NonNull
        } else {
            PointerNullability::MaybeNull
        });
    }
    f.set_return_nullability(returned_nullability(&f.body, &proven, params));
    CaptureStamp { proven: &proven }.visit_block(&mut f.body);
}

/// `NonNull` when every value `body` returns — each `return`'s and the tail's —
/// is one [`holds_non_null`] trusts. A body returning nothing proves it
/// vacuously: no value leaves it.
fn returned_nullability(
    body: &HirBlock,
    proven: &HashSet<LocalId>,
    params: &HashSet<ParamId>,
) -> PointerNullability {
    let mut returns = ReturnsProven {
        proven,
        params,
        all: body
            .result
            .as_deref()
            .is_none_or(|tail| holds_non_null(tail, proven, params)),
    };
    returns.visit_block(body);
    if returns.all {
        PointerNullability::NonNull
    } else {
        PointerNullability::MaybeNull
    }
}

struct ReturnsProven<'a> {
    proven: &'a HashSet<LocalId>,
    params: &'a HashSet<ParamId>,
    all: bool,
}

impl HirVisit for ReturnsProven<'_> {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        if let HirStmtKind::Return(Some(value)) = &stmt.kind {
            self.all &= holds_non_null(value, self.proven, self.params);
        }
        walk_hir_stmt(self, stmt);
    }
}

/// Greatest fixpoint of "each definition is non-null", seeded with every local
/// a `let` initialises and nothing defines opaquely. `params` are the
/// parameters proven at every call site.
pub(super) fn non_null_locals(body: &HirBlock, params: &HashSet<ParamId>) -> HashSet<LocalId> {
    let mut scan = Definitions::default();
    walk_hir_block(&mut scan, body);
    let candidates: Vec<LocalId> = scan
        .values
        .keys()
        .copied()
        .filter(|id| scan.declared.contains(id) && !scan.opaque.contains(id))
        .collect();

    // The kernel's shrink loop, one verdict per candidate per round: a local no
    // longer holds when some value it may take reads a local already demoted.
    let survivors = dataflow::refine_greatest_fixpoint_batch(candidates.len(), |active| {
        let proven: HashSet<LocalId> = candidates
            .iter()
            .zip(active)
            .filter_map(|(id, &on)| on.then_some(*id))
            .collect();
        candidates
            .iter()
            .map(|id| {
                scan.values
                    .get(id)
                    .is_none_or(|values| values.iter().all(|v| holds_non_null(v, &proven, params)))
            })
            .collect()
    });
    candidates
        .into_iter()
        .zip(survivors)
        .filter_map(|(id, on)| on.then_some(id))
        .collect()
}

/// A fresh allocation, a proven local or parameter, a cast of one, or a branch
/// whose every arm is. Not type-based: a call result, an unproven parameter or
/// a projection may carry a zeroed slot this body cannot see.
pub(super) fn holds_non_null(
    value: &HirExpr,
    proven: &HashSet<LocalId>,
    params: &HashSet<ParamId>,
) -> bool {
    let holds = |e: &HirExpr| holds_non_null(e, proven, params);
    match &value.kind {
        HirExprKind::Local(id) => proven.contains(id),
        HirExprKind::Param(id) => params.contains(id),
        HirExprKind::Cast(c) => holds(&c.expr),
        HirExprKind::Ternary(t) => holds(&t.then_expr) && holds(&t.else_expr),
        HirExprKind::Match(m) => m.arms.iter().all(|arm| holds(&arm.body)),
        HirExprKind::MatchType(m) => m.arms.iter().all(|arm| holds(&arm.body)),
        HirExprKind::Block(b) => b.result.as_deref().is_some_and(holds),
        HirExprKind::NullCoalesce(nc) => holds(&nc.lhs) && holds(&nc.rhs),
        HirExprKind::StackAlloc(_)
        | HirExprKind::ArenaAlloc(_)
        | HirExprKind::HeapAlloc(_)
        | HirExprKind::SharedAlloc(_)
        | HirExprKind::MallocArray(_)
        | HirExprKind::StructInit(_)
        | HirExprKind::ArrayInit(_)
        | HirExprKind::HeapArrayInit { .. }
        | HirExprKind::ArrayRepeat { .. }
        | HirExprKind::ArrayConcat { .. }
        | HirExprKind::TupleInit(_)
        | HirExprKind::ShareOwned(_) => true,
        HirExprKind::IntLiteral(_)
        | HirExprKind::FloatLiteral(_)
        | HirExprKind::BoolLiteral(_)
        | HirExprKind::CharLiteral(_)
        | HirExprKind::StringLiteral(_)
        | HirExprKind::NullLiteral
        | HirExprKind::Global(_)
        | HirExprKind::Field(_)
        | HirExprKind::SafeField(_)
        | HirExprKind::Index(_)
        | HirExprKind::ArrayLen(_)
        | HirExprKind::ScopedPath { .. }
        | HirExprKind::EnumCtor { .. }
        | HirExprKind::SelfExpr
        | HirExprKind::ArithBinary(_)
        | HirExprKind::CmpBinary(_)
        | HirExprKind::LogicBinary(_)
        | HirExprKind::BitBinary(_)
        | HirExprKind::RangeBinary(_)
        | HirExprKind::StringConcat { .. }
        | HirExprKind::Unary(_)
        | HirExprKind::Call(_)
        | HirExprKind::TupleAccess { .. }
        | HirExprKind::Assign(_)
        | HirExprKind::Compound(_)
        | HirExprKind::IncDec(_)
        | HirExprKind::Deref(_)
        | HirExprKind::AddrOf(_)
        | HirExprKind::RefcountInc { .. }
        | HirExprKind::RefcountDec { .. }
        | HirExprKind::TryUnwrapShared(_)
        | HirExprKind::Downgrade(_)
        | HirExprKind::UpgradeWeak(_)
        | HirExprKind::WeakDec(_)
        | HirExprKind::LayoutQuery(_)
        | HirExprKind::TypeCheck(_)
        | HirExprKind::Spawn(_)
        | HirExprKind::AsyncBlock(_)
        | HirExprKind::Await(_)
        | HirExprKind::HandleIsDone(_)
        | HirExprKind::HandleIsAlive(_)
        | HirExprKind::AwaitTimeout(_)
        | HirExprKind::CoroCreate(_)
        | HirExprKind::JoinCreate(_)
        | HirExprKind::Lambda(_)
        | HirExprKind::FnValue(_)
        | HirExprKind::Closure(_)
        | HirExprKind::EnvCapture(_)
        | HirExprKind::Prefetch(_)
        | HirExprKind::Error => false,
    }
}

/// What the body says about each local's values.
#[derive(Default)]
struct Definitions {
    /// Every value a `let` initialiser or a plain `x = v` stores. Cloned: the
    /// visitor lends each node for one call only.
    values: HashMap<LocalId, Vec<HirExpr>>,
    /// Locals introduced by a `let` that carries an initialiser.
    declared: HashSet<LocalId>,
    /// Locals given a value the scan cannot read.
    opaque: HashSet<LocalId>,
}

impl HirVisit for Definitions {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        if let HirStmtKind::VariableDecl(decl) = &stmt.kind {
            match &decl.init {
                Some(init) => {
                    self.declared.insert(decl.local);
                    self.values
                        .entry(decl.local)
                        .or_default()
                        .push(init.clone());
                }
                None => {
                    self.opaque.insert(decl.local);
                }
            }
        }
        walk_hir_stmt(self, stmt);
    }

    fn visit_expr(&mut self, expr: &HirExpr) {
        if let HirExprKind::Closure(closure) = &expr.kind {
            for capture in &closure.captures {
                let CaptureSource::Local(id) = capture.source else {
                    continue;
                };
                match capture.mode {
                    CaptureMode::ByValueCopy | CaptureMode::ByValueMove => {}
                    // The environment would point at the binding and could
                    // store any value through it.
                    CaptureMode::Borrow => {
                        self.opaque.insert(id);
                    }
                }
            }
        }
        match (&expr.kind, expr.kind.write()) {
            (HirExprKind::Assign(assign), Some(ExprWrite::Place(HirLValue::Local(id)))) => {
                self.values
                    .entry(*id)
                    .or_default()
                    .push((*assign.value).clone());
            }
            (_, Some(ExprWrite::Place(HirLValue::Local(id)))) => {
                self.opaque.insert(*id);
            }
            (_, Some(ExprWrite::AddrOf(inner))) => {
                if let HirExprKind::Local(id) = &inner.kind {
                    self.opaque.insert(*id);
                }
            }
            (_, Some(ExprWrite::Place(_))) | (_, None) => {}
        }
        walk_hir_expr(self, expr);
    }
}

/// Stamp each closure capture from the creating frame's proof.
struct CaptureStamp<'a> {
    proven: &'a HashSet<LocalId>,
}

impl HirVisitMut for CaptureStamp<'_> {
    fn visit_expr(&mut self, expr: &mut HirExpr) {
        if let HirExprKind::Closure(closure) = &mut expr.kind {
            for capture in &mut closure.captures {
                capture.set_nullability(match capture.source {
                    CaptureSource::Local(id) if self.proven.contains(&id) => {
                        PointerNullability::NonNull
                    }
                    CaptureSource::Local(_) | CaptureSource::Param(_) | CaptureSource::SelfRecv => {
                        PointerNullability::MaybeNull
                    }
                });
            }
        }
        walk_hir_expr_mut(self, expr);
    }
}

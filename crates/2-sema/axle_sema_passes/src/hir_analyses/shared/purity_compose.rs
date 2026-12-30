//! A direct call to a function whose purity is already known, read as the
//! effect that function has — the composition half of [`crate::hir_analyses::purity`].
//!
//! The body classification asks the recursive predicates of `axle_hir`
//! (`is_pure_arith_leaf`, `is_read_only_expr`), and to those a call is always a
//! side effect, and `top`, calling only a `memory(none)` `mid`, would read as
//! `Unknown`. Here each call to a classified direct callee is taken out of the
//! expression — replaced by a placeholder read of its result — and reported
//! with the callee's summary and its arguments; the caller classifies the rest
//! with the same predicates, the arguments on their own, and folds the
//! callee's effect in.
//!
//! # Which way it errs
//!
//! Only a [`HirCallTarget::Function`] is composed: its body is the one that
//! runs. A callee with no summary yet is left in place and taints the caller,
//! so the fixed point [`crate::hir_analyses::purity::run`] iterates starts from "nothing is
//! known" and only ever improves — a call cycle is never classified, which is
//! the sound answer. A read the callee makes is charged to the caller as a
//! read of memory outside its parameters: the callee's arguments are not
//! necessarily the caller's.

use std::collections::HashMap;
use std::mem;

use axle_hir_core::ids::{FunctionId, LocalId};
use axle_hir_core::verdict::PurityInfo;

use axle_hir::expr::{HirCallTarget, HirExpr, HirExprKind};
use axle_hir::visitor::{walk_hir_expr_mut, HirVisitMut};

/// An expression with its composable calls taken out.
pub(in crate::hir_analyses) struct Stripped {
    /// The expression, each composable call replaced by a read of a
    /// placeholder local of the call's type.
    pub(in crate::hir_analyses) rest: HirExpr,
    /// The summaries of the calls taken out.
    pub(in crate::hir_analyses) callees: Vec<PurityInfo>,
    /// Their arguments, still to be classified.
    pub(in crate::hir_analyses) args: Vec<HirExpr>,
}

/// The local a stripped call's result is read from. It names no binding: ids
/// are minted densely from zero, so the top of the range is never a function's
/// local, and the stripped copy is scratch the predicates classify by node kind
/// and drop, never resolve.
const PLACEHOLDER: LocalId = LocalId::new(u32::MAX);

/// `expr` with every call to a callee `table` summarises as at most reading
/// memory taken out, or `None` when it holds no such call.
pub(in crate::hir_analyses) fn strip_known_calls(
    expr: &HirExpr,
    table: &HashMap<FunctionId, PurityInfo>,
) -> Option<Stripped> {
    let mut stripper = Stripper {
        table,
        callees: Vec::new(),
        args: Vec::new(),
    };
    let mut rest = expr.clone();
    stripper.visit_expr(&mut rest);
    if stripper.callees.is_empty() {
        return None;
    }
    Some(Stripped {
        rest,
        callees: stripper.callees,
        args: stripper.args,
    })
}

struct Stripper<'a> {
    table: &'a HashMap<FunctionId, PurityInfo>,
    callees: Vec<PurityInfo>,
    args: Vec<HirExpr>,
}

/// The summary of a callee this pass composes: a direct call to a function
/// `table` summarises as writing nothing. Every other target is named so a new
/// one is decided here — a method or trait call may dispatch past the body the
/// table holds, and a builtin, constructor, vector op, indirect call or import
/// has no summary in it.
fn composed_callee(
    table: &HashMap<FunctionId, PurityInfo>,
    target: &HirCallTarget,
) -> Option<PurityInfo> {
    match target {
        HirCallTarget::Function(fid) => table
            .get(fid)
            .copied()
            .filter(|info| info.memory_effect.writes_nothing()),
        HirCallTarget::Method { .. }
        | HirCallTarget::TraitMethod { .. }
        | HirCallTarget::Builtin(_)
        | HirCallTarget::Constructor(_)
        | HirCallTarget::VectorBuiltin { .. }
        | HirCallTarget::Indirect(_)
        | HirCallTarget::Import(_) => None,
    }
}

impl HirVisitMut for Stripper<'_> {
    fn visit_expr(&mut self, expr: &mut HirExpr) {
        let summary = if let HirExprKind::Call(call) = &expr.kind {
            composed_callee(self.table, &call.target)
        } else {
            None
        };
        let Some(summary) = summary else {
            walk_hir_expr_mut(self, expr);
            return;
        };
        let placeholder = HirExprKind::Local(PLACEHOLDER);
        if let HirExprKind::Call(call) = mem::replace(&mut expr.kind, placeholder) {
            self.args.extend(call.args);
        }
        self.callees.push(summary);
    }
}

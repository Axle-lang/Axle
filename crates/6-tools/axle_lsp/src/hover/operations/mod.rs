//! The signature and the meaning of a call no function body answers.
//!
//! A vector operation, a word access and a compiler builtin have no declaration
//! to read: no parameter names, no doc comment. They are named calls all the
//! same, so they are described here as a declared function would be.
//!
//! Entry: an expression of the analysed program. Exit: its [`Operation`], or `None` for a
//! call whose declaration speaks for itself.

mod compiler_call;
mod lowered_call;
mod vector;
mod word_access;

use axle_hir_core::tables::builtins;

use axle_hir::expr::{HirCallExpr, HirCallTarget, HirExpr, HirExprKind};
use axle_hir::program::HirProgram;

/// What a hover says of a call that has no declaration.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Operation {
    /// The call as its declaration would read, with the types of this call.
    pub(super) signature: String,
    pub(super) description: String,
}

impl Operation {
    /// The operation `expr` is, `written` being the word the cursor is on.
    pub(super) fn of(hir: &HirProgram, expr: &HirExpr, written: &str) -> Option<Self> {
        match &expr.kind {
            HirExprKind::Call(call) => Self::of_call(call),
            _ => lowered_call::describe(hir, expr, written),
        }
    }

    fn of_call(call: &HirCallExpr) -> Option<Self> {
        match &call.target {
            HirCallTarget::VectorBuiltin { shape, op } => {
                Some(vector::describe(*shape, *op, call.args.len()))
            }
            HirCallTarget::Builtin(id) => builtins::word_intrinsic(*id)
                .map(word_access::describe)
                .or_else(|| compiler_call::describe(builtins::name_for(*id)?)),
            HirCallTarget::Function(_)
            | HirCallTarget::Method { .. }
            | HirCallTarget::TraitMethod { .. }
            | HirCallTarget::Constructor(_)
            | HirCallTarget::Indirect(_)
            | HirCallTarget::Import(_) => None,
        }
    }
}

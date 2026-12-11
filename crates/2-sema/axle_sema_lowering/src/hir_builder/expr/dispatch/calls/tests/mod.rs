//! Unit tests for function and method call lowering, by what is dispatched.

mod function_calls;
mod handle_verbs;
mod method_dispatch;

use axle_diagnostics::Span;
use axle_hir_core::ids::{FunctionId, MethodId, TypeId};
use axle_hir_core::ty::HirType;

use axle_ast::declaration::{Mutability, Visibility};
use axle_ast::expression::{Expression, ExpressionKind};
use axle_ast::NodeId;
use axle_hir::expr::{HirCallTarget, HirExprKind};
use axle_hir::program::HirTypeDef;
use axle_hir::stmt::HirBlock;

use super::{shared_call, task_methods, weak_call};
use crate::error::ErrorCode;
use crate::hir_builder::ctx::LowerCtx;
use crate::hir_builder::expr::dispatch::calls::*;

pub(super) fn sp() -> Span {
    Span::new(0, 1)
}

pub(super) fn int(v: i128) -> Expression {
    Expression::new(ExpressionKind::IntLiteral(v), sp(), NodeId::new(0))
}

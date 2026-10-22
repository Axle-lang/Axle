//! `HirLambda` — a lambda body, stored apart from the expression that names it.

use axle_diagnostics::Span;

use super::binding::HirParameter;
use crate::ids::LambdaId;
use crate::stmt::HirBlock;
use crate::ty::HirType;

/// A lambda body, stored separately from the `HirExpr::Lambda(LambdaId)`
/// reference that introduces it.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct HirLambda {
    pub id: LambdaId,
    pub params: Vec<HirParameter>,
    pub return_type: HirType,
    pub body: HirBlock,
    pub is_async: bool,
    pub span: Span,
}

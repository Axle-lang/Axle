//! **E0001 non-bool condition** on `if` / `while` / `do-while` / `for`.
//!
//! Surfaced through a `HirVisit` walk that fires `require_bool` on
//! every condition expression. Technically a typing rule rather than
//! a flow rule — the eventual home (vague 3 follow-up) is
//! `check/types/cond.rs`. Lives under `flow/` for now to keep the
//! existing `check::flow::run` orchestration intact.

use crate::error::SemanticError;
use crate::pretty::pretty_type;
use axle_hir::visitor::{walk_hir_stmt, HirVisit};
use axle_hir::{HirExpr, HirFunction, HirStmt, HirStmtKind, HirType, HirTypeDef, TypeId};

/// Walk one function body and emit `E0001` for every non-bool
/// condition.
pub fn check_function(
    f: &HirFunction,
    types: &[(TypeId, HirTypeDef)],
    errors: &mut Vec<SemanticError>,
) {
    BoolConditionChecker { errors, types }.visit_block(&f.body);
}

struct BoolConditionChecker<'a> {
    errors: &'a mut Vec<SemanticError>,
    types: &'a [(TypeId, HirTypeDef)],
}

impl<'a> HirVisit for BoolConditionChecker<'a> {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        match &stmt.kind {
            HirStmtKind::If(i) => require_bool(&i.condition, "if", self.types, self.errors),
            HirStmtKind::While(w) => require_bool(&w.condition, "while", self.types, self.errors),
            HirStmtKind::DoWhile(dw) => {
                require_bool(&dw.condition, "do-while", self.types, self.errors)
            }
            HirStmtKind::ForLoop(fl) => {
                if let Some(c) = &fl.condition {
                    require_bool(c, "for", self.types, self.errors);
                }
            }
            _ => {}
        }
        walk_hir_stmt(self, stmt);
    }
}

fn require_bool(
    expr: &HirExpr,
    ctx_name: &str,
    types: &[(TypeId, HirTypeDef)],
    errors: &mut Vec<SemanticError>,
) {
    if !matches!(expr.ty, HirType::Bool) {
        errors.push(SemanticError::non_bool_condition(
            ctx_name,
            &pretty_type(types, &expr.ty),
            expr.span,
        ));
    }
}

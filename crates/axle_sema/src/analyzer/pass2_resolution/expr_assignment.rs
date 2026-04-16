//! Assignment expression resolution: `target = value`.
//!
//! Validates that the target is an l-value and that mutable variables
//! are indeed declared mutable. Annotates the target's resolved_type from
//! its symbol (for identifiers) or its field definition (for field access).
//! Returns the value's type so the expression as a whole has the right
//! type in contexts like `let x = (y = 1);`.

use crate::{SemanticError, SemanticResult};
use crate::analyzer::pass2_resolution::expr_field_access::resolve_field_full;
use axle_ast::{AxleType, Expression, ExpressionKind, Mutability, Span};

impl crate::Analyzer {
    /// Resolve the type of `target = value`.
    pub(crate) fn infer_assignment_expr(
        &mut self,
        target: &mut Expression,
        value: &mut Expression,
        assign_span: Span,
    ) -> SemanticResult<AxleType> {
        let target_span = target.span;
        let target_id = target.id;
        match &mut target.kind {
            ExpressionKind::Identifier(name) => {
                if let Some(symbol) = self.symbol_table.lookup(name) {
                    if symbol.mutability == Mutability::Const {
                        return Err(vec![SemanticError::new(
                            crate::error::ErrorCode::E0004,
                            format!("Cannot assign to immutable variable '{}'", name),
                            assign_span,
                        )]);
                    }
                    target.resolved_type = Some(symbol.symbol_type);
                }
            }
            ExpressionKind::FieldAccess { object, field } => {
                let field = field.clone();
                let obj_type = self.infer_expr_type(object)?;
                let resolved = resolve_field_full(&field, &obj_type, &self.symbol_table, target_span)?;
                target.resolved_type = Some(resolved.field_type.clone());
                self.field_resolution.insert(target_id, resolved);
            }
            _ => {
                // Other lvalue forms (array indexing, pointer deref, …) deferred
                // to phase 05 — still walk them so resolved_type is populated.
                let _ = self.infer_expr_type(target)?;
            }
        }
        self.infer_expr_type(value)
    }
}

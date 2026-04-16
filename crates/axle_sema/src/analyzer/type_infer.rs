//! Type inference for expressions and statements.
//!
//! Contains all expression type inference helpers (infer_expr_type, check_binary_op, etc.)
//! and Pass 3 which walks the AST to populate the type_map for codegen lookups.

use crate::{NodeKey, SemanticError, SemanticResult, SymbolKind, TypeChecker};
use crate::analyzer::pass2_resolution::{
    expr_binary_arith, expr_binary_bitwise, expr_binary_cmp, expr_binary_logic,
    expr_binary_range, expr_field_access::resolve_field_full, expr_index_access,
    expr_literals, expr_string_concat, expr_unary,
};
use axle_ast::{
    AxleType, BinaryOp, Expression, ExpressionKind,
    Mutability,
};

/// Type inference implementation.
impl crate::Analyzer {
    /// Infer the type of an expression, record it on the AST node, and (for
    /// backwards compatibility) also record it in the span-keyed type_map.
    ///
    /// The primary source of truth is `expr.resolved_type` (written for every
    /// visited expression kind). The parallel `type_map` is only written for
    /// "simple" expression kinds whose spans never collide with sub-expressions;
    /// it will be deleted in Phase F of the rearchitecture plan.
    ///
    /// Returns the inferred [`AxleType`] for the expression, or a list of
    /// semantic errors if type inference fails.
    pub(crate) fn infer_expr_type(&mut self, expr: &mut Expression) -> SemanticResult<AxleType> {
        let ty = self.infer_expr_type_inner(expr)?;

        // Primary: write on the AST node itself — no span collisions possible.
        expr.resolved_type = Some(ty.clone());

        // Legacy parallel map (BUG-S1 workaround) kept only for "simple" kinds whose
        // span.start never collides with a sub-expression. Removed in Phase F.
        let should_record = matches!(
            &expr.kind,
            ExpressionKind::IntLiteral(_)
                | ExpressionKind::FloatLiteral(_)
                | ExpressionKind::StringLiteral(_)
                | ExpressionKind::StringInterpolation(_)
                | ExpressionKind::BoolLiteral(_)
                | ExpressionKind::CharLiteral(_)
                | ExpressionKind::NullLiteral
                | ExpressionKind::Identifier(_)
                | ExpressionKind::FunctionCall { .. }
                | ExpressionKind::ArrayInit(_)
                | ExpressionKind::Malloc { .. }
        );

        if should_record {
            self.type_map
                .insert(NodeKey::new(expr.span.start), ty.clone());
        }

        Ok(ty)
    }

    /// Infer expression type WITHOUT recording in type_map.
    /// Used by Phase 3 to avoid overwriting Phase 2's type_map entries.
    /// Still writes `resolved_type` on the AST node (primary source of truth).
    pub(crate) fn infer_expr_type_no_record(&mut self, expr: &mut Expression) -> SemanticResult<AxleType> {
        let ty = self.infer_expr_type_inner(expr)?;
        expr.resolved_type = Some(ty.clone());
        Ok(ty)
    }

    /// Inner dispatch for expression type inference (does not write type_map).
    fn infer_expr_type_inner(&mut self, expr: &mut Expression) -> SemanticResult<AxleType> {
        let expr_span = expr.span;
        let expr_id = expr.id;
        match &mut expr.kind {
            ExpressionKind::IntLiteral(_) => Ok(expr_literals::int_literal()),
            ExpressionKind::FloatLiteral(_) => Ok(expr_literals::float_literal()),
            ExpressionKind::StringLiteral(_) | ExpressionKind::StringInterpolation(_) => {
                Ok(expr_literals::string_literal())
            }
            ExpressionKind::BoolLiteral(_) => Ok(expr_literals::bool_literal()),
            ExpressionKind::CharLiteral(_) => Ok(expr_literals::char_literal()),
            ExpressionKind::NullLiteral => Ok(expr_literals::null_literal()),
            ExpressionKind::Identifier(name) => {
                let name = name.clone();
                self.infer_identifier_type(&name, expr_span)
            }
            ExpressionKind::Binary { left, op, right } => {
                let op = op.clone();
                let left_type = self.infer_expr_type(left)?;
                let right_type = self.infer_expr_type(right)?;
                dispatch_binary(&op, &left_type, &right_type, expr_span)
            }
            ExpressionKind::Ternary {
                condition,
                then_expr,
                else_expr,
            } => self.infer_ternary_expr(condition, then_expr, else_expr),
            ExpressionKind::FunctionCall { callee, args, .. } => {
                self.infer_function_call_expr(expr_id, callee, args, expr_span)
            }
            ExpressionKind::Assignment { target, value } => {
                self.infer_assignment_expr(target, value, expr_span)
            }
            ExpressionKind::FieldAccess { object, field } => {
                let field = field.clone();
                let obj_type = self.infer_expr_type(object)?;
                let resolved = resolve_field_full(&field, &obj_type, &self.symbol_table, expr_span)?;
                let field_type = resolved.field_type.clone();
                self.field_resolution.insert(expr_id, resolved);
                Ok(field_type)
            }
            ExpressionKind::Unary { op, operand } => {
                let op = op.clone();
                let operand_type = self.infer_expr_type(operand)?;
                expr_unary::check(&op, &operand_type, expr_span)
            }
            ExpressionKind::Match { value: _, arms } => self.infer_match_expr(arms),
            ExpressionKind::ArrayInit(elements) => self.infer_array_init_expr(elements, expr_span),
            ExpressionKind::IndexAccess { object, .. } => {
                let array_type = self.infer_expr_type(object)?;
                expr_index_access::check(&array_type)
            }
            ExpressionKind::Malloc { target_type, count } => {
                let target_type = target_type.clone();
                self.infer_malloc_expr(&target_type, count)
            }
            ExpressionKind::Await { future, .. } => {
                // Delegate to future's type; real async resolution deferred to phase 07.
                self.infer_expr_type(future)
            }
            ExpressionKind::New { class_name, args, .. } => {
                let class_name = class_name.clone();
                self.infer_new_expr(expr_id, &class_name, args)
            }
            ExpressionKind::Block(block) => {
                // Block expression: type-check all statements, return Void (no value produced)
                for stmt in &mut block.statements {
                    self.check_statement(stmt)?;
                }
                Ok(AxleType::Void)
            }
            // Catch-all for expression kinds deferred to later phases:
            // - Lambda functions (Phase 14: Generics)
            // - Spawn/await details (Phase 07: Concurrency)
            // - Other unimplemented variants
            _ => Ok(AxleType::Inferred),
        }
    }

    /// Check if a type is a generic type parameter (TypeAlias with Inferred target).
    /// Used to skip type-mismatch errors when a generic return type is assigned to a concrete type.
    pub(crate) fn is_generic_type_param(&self, ty: &AxleType) -> bool {
        if let AxleType::Named { name, .. } = ty {
            if let Some(sym) = self.symbol_table.lookup(name) {
                if let SymbolKind::TypeAlias { target } = &sym.kind {
                    return matches!(target.as_ref(), AxleType::Inferred);
                }
            }
        }
        false
    }

    /// Check if `actual` type is compatible with `expected` type, including subtype polymorphism.
    pub(crate) fn is_type_compatible(&self, expected: &AxleType, actual: &AxleType) -> bool {
        if TypeChecker::is_assignable(expected, actual) {
            return true;
        }
        // Check subtype: actual is a class that implements/extends expected
        let expected_name = match expected {
            AxleType::Named { name, .. } => name.as_str(),
            _ => return false,
        };
        let actual_name = match actual {
            AxleType::Named { name, .. } => name.as_str(),
            AxleType::Pointer(inner) => match inner.as_ref() {
                AxleType::Named { name, .. } => name.as_str(),
                _ => return false,
            },
            _ => return false,
        };
        self.class_is_subtype_of(actual_name, expected_name)
    }

    /// Check if a class or struct is a subtype of another (via inheritance or interface impl).
    fn class_is_subtype_of(&self, type_name: &str, super_name: &str) -> bool {
        if type_name == super_name {
            return true;
        }
        if let Some(symbol) = self.symbol_table.lookup(type_name) {
            match &symbol.kind {
                SymbolKind::Class { base, interfaces, .. } => {
                    // Check extends
                    if let Some(b) = base {
                        if b == super_name || self.class_is_subtype_of(b, super_name) {
                            return true;
                        }
                    }
                    // Check implements
                    for iface in interfaces {
                        if iface == super_name || self.class_is_subtype_of(iface, super_name) {
                            return true;
                        }
                    }
                }
                SymbolKind::Struct { implements, .. } => {
                    // Check implements (structs can implement interfaces)
                    for iface in implements {
                        if iface == super_name || self.class_is_subtype_of(iface, super_name) {
                            return true;
                        }
                    }
                }
                _ => {}
            }
        }
        false
    }

}

/// Exhaustive binary-operator dispatcher: one branch per thematic module.
/// The `+` operator is overloaded: if either operand is a string, the
/// dispatch routes to string concatenation; otherwise arithmetic.
fn dispatch_binary(
    op: &BinaryOp,
    left: &AxleType,
    right: &AxleType,
    span: axle_ast::Span,
) -> SemanticResult<AxleType> {
    match op {
        BinaryOp::Add => expr_string_concat::check(left, right, span),
        BinaryOp::Sub | BinaryOp::Mul | BinaryOp::Div | BinaryOp::Mod => {
            expr_binary_arith::check(left, right, span)
        }
        BinaryOp::Eq | BinaryOp::NotEq => expr_binary_cmp::check_equality(left, right, span),
        BinaryOp::Less | BinaryOp::LessEq | BinaryOp::Greater | BinaryOp::GreaterEq => {
            expr_binary_cmp::check_ordering(left, right, span)
        }
        BinaryOp::And | BinaryOp::Or => expr_binary_logic::check(left, right, span),
        BinaryOp::BitAnd
        | BinaryOp::BitOr
        | BinaryOp::BitXor
        | BinaryOp::ShiftLeft
        | BinaryOp::ShiftRight => expr_binary_bitwise::check(left, right, span),
        BinaryOp::Range | BinaryOp::RangeInclusive => expr_binary_range::check(left, right, span),
    }
}

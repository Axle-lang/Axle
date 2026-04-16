//! Type inference for expressions and statements.
//!
//! Contains all expression type inference helpers (infer_expr_type, check_binary_op, etc.)
//! and Pass 3 which walks the AST to populate the type_map for codegen lookups.

use crate::{SemanticError, SemanticResult, SymbolKind, TypeChecker};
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
    /// Infer the type of an expression and record it on the AST node.
    ///
    /// Since Phase F, the AST node's `resolved_type` is the only source of
    /// truth — the legacy span-keyed type_map is gone.
    ///
    /// Returns the inferred [`AxleType`] for the expression, or a list of
    /// semantic errors if type inference fails.
    pub(crate) fn infer_expr_type(&mut self, expr: &mut Expression) -> SemanticResult<AxleType> {
        let ty = self.infer_expr_type_inner(expr)?;
        expr.resolved_type = Some(ty.clone());
        Ok(ty)
    }

    /// Inner dispatch for expression type inference.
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
            ExpressionKind::Match { value, arms } => self.infer_match_expr(value, arms),
            ExpressionKind::ArrayInit(elements) => self.infer_array_init_expr(elements, expr_span),
            ExpressionKind::IndexAccess { object, index } => {
                let array_type = self.infer_expr_type(object)?;
                // Walk the index too so its sub-expressions carry
                // resolved_type (numeric-index validation is still the
                // caller's responsibility — today we only type-check
                // the element access).
                let _ = self.infer_expr_type(index)?;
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

            // === Expression kinds that walk a sub-expression and adopt its type.
            ExpressionKind::SafeFieldAccess { object, field } => {
                let field = field.clone();
                let obj_type = self.infer_expr_type(object)?;
                let resolved =
                    resolve_field_full(
                        &field,
                        &obj_type,
                        &self.symbol_table,
                        expr_span,
                    )?;
                let field_type = resolved.field_type.clone();
                self.field_resolution.insert(expr_id, resolved);
                Ok(AxleType::Nullable(Box::new(field_type)))
            }
            ExpressionKind::Cast { expr: inner, target_type } => {
                let target_type = target_type.clone();
                let _ = self.infer_expr_type(inner)?;
                Ok(target_type)
            }
            ExpressionKind::TypeCheck { expr: inner, .. }
            | ExpressionKind::TypeCheckNot { expr: inner, .. } => {
                let _ = self.infer_expr_type(inner)?;
                Ok(AxleType::Boolean)
            }
            ExpressionKind::AddressOf(inner) => {
                let ty = self.infer_expr_type(inner)?;
                Ok(AxleType::Pointer(Box::new(ty)))
            }
            ExpressionKind::Dereference(inner) => {
                let ty = self.infer_expr_type(inner)?;
                match ty {
                    AxleType::Pointer(t) => Ok(*t),
                    _ => Ok(AxleType::Inferred),
                }
            }
            ExpressionKind::CompoundAssignment { target, value, .. } => {
                let _ = self.infer_expr_type(target)?;
                self.infer_expr_type(value)
            }
            ExpressionKind::PostIncrement(inner)
            | ExpressionKind::PostDecrement(inner)
            | ExpressionKind::PreIncrement(inner)
            | ExpressionKind::PreDecrement(inner) => self.infer_expr_type(inner),
            ExpressionKind::Spawn(inner) => {
                let inner_ty = self.infer_expr_type(inner)?;
                Ok(AxleType::Future(Box::new(inner_ty)))
            }
            ExpressionKind::AsyncBlock(block) => {
                for stmt in &mut block.statements {
                    self.check_statement(stmt)?;
                }
                Ok(AxleType::Inferred)
            }
            ExpressionKind::MethodCall { object, args, .. } => {
                let _ = self.infer_expr_type(object)?;
                for arg in args.iter_mut() {
                    self.infer_expr_type(arg).map(|_| ())?;
                }
                Ok(AxleType::Inferred)
            }
            ExpressionKind::ScopedPath { namespace, .. } => {
                let _ = self.infer_expr_type(namespace)?;
                Ok(AxleType::Inferred)
            }
            ExpressionKind::StructInit { name, fields } => {
                let name = name.clone();
                for field in fields.iter_mut() {
                    self.infer_expr_type(&mut field.value).map(|_| ())?;
                }
                Ok(AxleType::Named {
                    name,
                    generic_args: vec![],
                })
            }
            ExpressionKind::TupleInit(elements) => {
                // Walk sub-expressions so their resolved_type is set,
                // but leave the tuple's own type as Inferred — the
                // current type system has no integer-widening rule, so
                // binding precisely would mis-reject `(1, 2)` against a
                // declared `(i64, i64)`. Tighten in a follow-up.
                for e in elements.iter_mut() {
                    self.infer_expr_type(e).map(|_| ())?;
                }
                Ok(AxleType::Inferred)
            }
            ExpressionKind::Lambda { .. } => {
                // TODO(Phase 14 Generics): walk the lambda body and
                // synthesise a Function type. For now we leave the body
                // un-walked and return Inferred.
                Ok(AxleType::Inferred)
            }
            ExpressionKind::This => {
                // Prefer the enclosing class context (set by T1 when we
                // descend into a class body), but also fall back to the
                // `self` parameter that synthesized constructors/methods
                // carry — keeps behaviour correct even before class
                // bodies are walked with an active ClassCtx.
                if let Some(class_name) = self.current_class_name() {
                    Ok(AxleType::Pointer(Box::new(AxleType::Named {
                        name: class_name.to_string(),
                        generic_args: vec![],
                    })))
                } else if let Some(self_sym) = self.symbol_table.lookup("self") {
                    Ok(self_sym.symbol_type)
                } else {
                    Ok(AxleType::Inferred)
                }
            }

            // === Compiler-inserted nodes. Pass 5 is the only producer;
            //     Pass 2 should never see them. Still exhaustive so a
            //     future pass synthesising one of these at the wrong
            //     time doesn't silently pass here.
            ExpressionKind::ArenaAllocate { class_name, .. } => {
                Ok(AxleType::Pointer(Box::new(AxleType::Named {
                    name: class_name.clone(),
                    generic_args: vec![],
                })))
            }
            ExpressionKind::RefcountIncrement { object }
            | ExpressionKind::RefcountDecrement { object } => self.infer_expr_type(object),

            // === Parser-produced error placeholder — already reported.
            ExpressionKind::Error => Ok(AxleType::Error),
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

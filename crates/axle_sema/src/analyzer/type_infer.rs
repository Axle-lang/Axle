//! Type inference for expressions and statements.
//!
//! Contains all expression type inference helpers (infer_expr_type, check_binary_op, etc.)
//! and Pass 3 which walks the AST to populate the type_map for codegen lookups.

use crate::{NodeKey, SemanticError, SemanticResult, SymbolKind, TypeChecker};
use crate::analyzer::pass2_resolution::{
    expr_binary_arith, expr_binary_bitwise, expr_binary_cmp, expr_binary_logic,
    expr_binary_range, expr_literals, expr_string_concat,
};
use crate::type_inference::infer_field_type;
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
            } => self.infer_ternary(condition, then_expr, else_expr),
            ExpressionKind::FunctionCall { callee, args, .. } => {
                self.infer_function_call(callee, args, expr_span)
            }
            ExpressionKind::Assignment { target, value } => {
                self.infer_assignment(target, value, expr_span)
            }
            ExpressionKind::FieldAccess { object, field } => {
                let obj_type = self.infer_expr_type(object)?;
                infer_field_type(field, &obj_type, &self.symbol_table, expr_span)
            }
            ExpressionKind::Unary { op, operand } => {
                let op = op.clone();
                self.infer_unary(&op, operand, expr_span)
            }
            ExpressionKind::Match { value: _, arms } => self.infer_match(arms),
            ExpressionKind::ArrayInit(elements) => self.infer_array_init(elements, expr_span),
            ExpressionKind::IndexAccess { object, .. } => {
                let array_type = self.infer_expr_type(object)?;
                match array_type {
                    AxleType::Array { element_type, .. } => Ok(*element_type),
                    AxleType::Pointer(inner) => Ok(*inner),
                    _ => Ok(AxleType::Inferred),
                }
            }
            ExpressionKind::Malloc { target_type, count } => {
                let target_type = target_type.clone();
                self.infer_malloc(&target_type, count)
            }
            ExpressionKind::Await { future, .. } => {
                // Delegate to future's type; real async resolution deferred to phase 07.
                self.infer_expr_type(future)
            }
            ExpressionKind::New { class_name, args, .. } => {
                let class_name = class_name.clone();
                // Type-check constructor arguments
                for arg in args {
                    self.infer_expr_type(arg).map(|_| ())?;
                }
                // `new ClassName(args)` returns a pointer to the class
                Ok(AxleType::Pointer(Box::new(AxleType::Named {
                    name: class_name,
                    generic_args: vec![],
                })))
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

    fn infer_ternary(
        &mut self,
        condition: &mut Expression,
        then_expr: &mut Expression,
        else_expr: &mut Expression,
    ) -> SemanticResult<AxleType> {
        let cond_type = self.infer_expr_type(condition)?;
        if cond_type != AxleType::Boolean {
            return Err(vec![SemanticError::new(
                crate::error::ErrorCode::E0001,
                "Ternary condition must be bool",
                condition.span,
            )]);
        }
        let then_type = self.infer_expr_type(then_expr)?;
        let else_span = else_expr.span;
        let else_type = self.infer_expr_type(else_expr)?;

        // Verify that both branches have compatible types
        if !TypeChecker::is_assignable(&then_type, &else_type) {
            return Err(vec![SemanticError::new(
                crate::error::ErrorCode::E0001,
                format!("Ternary branches have incompatible types: {} vs {}", then_type, else_type),
                else_span,
            )]);
        }
        Ok(then_type)
    }

    fn infer_function_call(
        &mut self,
        callee: &mut Expression,
        args: &mut [Expression],
        call_span: axle_ast::Span,
    ) -> SemanticResult<AxleType> {
        if let ExpressionKind::Identifier(func_name) = &callee.kind {
            let func_name = func_name.clone();
            let callee_span = callee.span;
            // Annotate callee with its symbol type when it resolves to a function.
            if let Some(sym) = self.symbol_table.lookup(&func_name) {
                callee.resolved_type = Some(sym.symbol_type);
            }
            return self.infer_named_call(&func_name, args, callee_span, call_span);
        }

        // Complex callee (method call, closure call, etc.): type-check args for
        // errors but defer callee resolution to phase 05 method resolution.
        let _ = self.infer_expr_type(callee)?;
        for arg in args {
            self.infer_expr_type(arg).map(|_| ())?;
        }
        Ok(AxleType::Inferred)
    }

    fn infer_named_call(
        &mut self,
        func_name: &str,
        args: &mut [Expression],
        callee_span: axle_ast::Span,
        call_span: axle_ast::Span,
    ) -> SemanticResult<AxleType> {
        if let Some(symbol) = self.symbol_table.lookup(func_name) {
            match symbol.kind {
                SymbolKind::Function {
                    return_type,
                    params,
                    is_variadic,
                    ..
                } => {
                    // Check argument count unless function is variadic (print, println, etc.)
                    if !is_variadic && args.len() != params.len() {
                        self.errors.push(SemanticError::wrong_argument_count(
                            params.len(),
                            args.len(),
                            call_span,
                        ));
                    }
                    for (i, arg) in args.iter_mut().enumerate() {
                        let arg_span = arg.span;
                        let arg_type = self.infer_expr_type(arg)?;
                        if i < params.len() && !self.is_type_compatible(&params[i], &arg_type) {
                            self.errors.push(SemanticError::type_mismatch(
                                format!(
                                    "Argument {} type mismatch: expected {}, found {}",
                                    i,
                                    params[i],
                                    arg_type
                                ),
                                arg_span,
                            ));
                        }
                    }
                    // If the return type is a generic type param (e.g. T from fn<T>), return Inferred
                    // so callers can assign the result to any concrete type without a false mismatch.
                    let resolved_return = if self.is_unresolved_named(&return_type) {
                        AxleType::Inferred
                    } else {
                        *return_type
                    };
                    return Ok(resolved_return);
                }
                SymbolKind::Class { .. } => {
                    // Constructor call without 'new': e.g. DivisionByZeroException(args)
                    for arg in args {
                        if let Err(e) = self.infer_expr_type(arg) {
                            self.errors.extend(e);
                        }
                    }
                    return Ok(AxleType::Named {
                        name: func_name.to_string(),
                        generic_args: vec![],
                    });
                }
                SymbolKind::Import { .. } => {
                    // Imported symbol: callable with inferred return type (resolved at link time)
                    for arg in args {
                        self.infer_expr_type(arg).map(|_| ())?;
                    }
                    return Ok(AxleType::Inferred);
                }
                _ => {
                    // Symbol exists but is not a function
                    return Err(vec![SemanticError::new(
                        crate::error::ErrorCode::E0001,
                        format!("'{}' is not a function or import", func_name),
                        callee_span,
                    )]);
                }
            }
        }
        // Undefined symbol: in a throw context (exception constructors), suppress the error.
        // Otherwise, report an undefined variable error.
        if !self.in_throw_context {
            return Err(vec![SemanticError::undefined_variable(func_name, callee_span)]);
        }
        // In throw context: type-check args but don't error on the undefined callee itself
        for arg in args {
            if let Err(e) = self.infer_expr_type(arg) {
                self.errors.extend(e);
            }
        }
        Ok(AxleType::Inferred)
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

    /// Check if a Named type is unresolved at the current call site — i.e. it's not in scope.
    /// Used to detect generic type params like `T` that appear in function return types
    /// but are not valid concrete types at the call site.
    fn is_unresolved_named(&self, ty: &AxleType) -> bool {
        if let AxleType::Named { name, .. } = ty {
            return self.symbol_table.lookup(name).is_none();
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

    fn infer_assignment(
        &mut self,
        target: &mut Expression,
        value: &mut Expression,
        assign_span: axle_ast::Span,
    ) -> SemanticResult<AxleType> {
        // Resolve target type (also populates resolved_type on sub-expressions).
        let target_span = target.span;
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
                // Infer the object type and field type to ensure compatibility
                let obj_type = self.infer_expr_type(object)?;
                let field_type = infer_field_type(field, &obj_type, &self.symbol_table, target_span)?;
                target.resolved_type = Some(field_type);
                // Field assignment is mutable by nature (fields are always assignable if they exist)
            }
            _ => {
                // Other lvalue forms (array indexing, etc.) deferred to phase 05
                let _ = self.infer_expr_type(target)?;
            }
        }
        self.infer_expr_type(value)
    }

    fn infer_unary(
        &mut self,
        op: &axle_ast::UnaryOp,
        operand: &mut Expression,
        expr_span: axle_ast::Span,
    ) -> SemanticResult<AxleType> {
        use axle_ast::UnaryOp;
        let operand_type = self.infer_expr_type(operand)?;
        match op {
            UnaryOp::LogicalNot => {
                let normalized = TypeChecker::normalize(&operand_type);
                if normalized != AxleType::Boolean && normalized != AxleType::Inferred {
                    return Err(vec![SemanticError::type_mismatch(
                        "Logical not requires bool type",
                        expr_span,
                    )]);
                }
                Ok(AxleType::Boolean)
            }
            UnaryOp::Negate => {
                if !TypeChecker::is_numeric(&operand_type) {
                    return Err(vec![SemanticError::type_mismatch(
                        "Negation requires numeric type",
                        expr_span,
                    )]);
                }
                Ok(operand_type)
            }
            UnaryOp::BitNot => {
                if !TypeChecker::is_integer(&operand_type) {
                    return Err(vec![SemanticError::type_mismatch(
                        "Bitwise not requires integer type",
                        expr_span,
                    )]);
                }
                Ok(operand_type)
            }
        }
    }

    /// Infer the result type of a `match` expression from its arms.
    fn infer_match(&mut self, arms: &mut [axle_ast::MatchArm]) -> SemanticResult<AxleType> {
        if arms.is_empty() {
            return Ok(AxleType::Inferred);
        }
        let (first, rest) = arms.split_first_mut().expect("arms is non-empty");
        let first_arm_type = self.infer_expr_type(&mut first.body)?;
        for arm in rest.iter_mut() {
            let arm_span = arm.span;
            let arm_type = self.infer_expr_type(&mut arm.body)?;
            // Match arms must have compatible types (use assignability to allow some promotion)
            if arm_type != first_arm_type && !TypeChecker::is_assignable(&first_arm_type, &arm_type) {
                self.errors.push(SemanticError::type_mismatch(
                    format!(
                        "Match arm type mismatch: expected {}, found {}",
                        first_arm_type,
                        arm_type
                    ),
                    arm_span,
                ));
            }
        }
        Ok(first_arm_type)
    }

    /// Infer the type of an array literal from its elements.
    fn infer_array_init(
        &mut self,
        elements: &mut [Expression],
        array_span: axle_ast::Span,
    ) -> SemanticResult<AxleType> {
        if elements.is_empty() {
            return Ok(AxleType::Array {
                element_type: Box::new(AxleType::Inferred),
                size: None,
            });
        }

        let (first, rest) = elements.split_first_mut().expect("non-empty");
        let elem_type = self.infer_expr_type(first)?;
        for elem in rest.iter_mut() {
            let elem_span = elem.span;
            let ty = self.infer_expr_type(elem)?;
            if !TypeChecker::is_assignable(&elem_type, &ty) {
                self.errors.push(SemanticError::type_mismatch(
                    format!(
                        "Array element type mismatch: expected {}, found {}",
                        elem_type,
                        ty
                    ),
                    elem_span,
                ));
            }
        }

        // `usize` can exceed `u64` only on hypothetical >64-bit targets.
        // `try_from` makes this explicit and avoids a truncating `as` cast.
        let size_u64 = u64::try_from(elements.len()).map_err(|_| {
            vec![SemanticError::type_mismatch(
                "Array size exceeds u64 range",
                array_span,
            )]
        })?;

        Ok(AxleType::Array {
            element_type: Box::new(elem_type),
            size: Some(size_u64),
        })
    }

    /// Infer the result type of a `malloc` expression.
    fn infer_malloc(
        &mut self,
        target_type: &AxleType,
        count: &mut Expression,
    ) -> SemanticResult<AxleType> {
        let count_span = count.span;
        let count_type = self.infer_expr_type(count)?;
        if !TypeChecker::is_numeric(&count_type) {
            return Err(vec![SemanticError::type_mismatch(
                "Malloc count must be numeric",
                count_span,
            )]);
        }
        Ok(AxleType::Pointer(Box::new(target_type.clone())))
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

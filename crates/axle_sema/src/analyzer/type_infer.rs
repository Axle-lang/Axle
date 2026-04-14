//! Type inference for expressions and statements.
//!
//! Contains all expression type inference helpers (infer_expr_type, check_binary_op, etc.)
//! and Pass 3 which walks the AST to populate the type_map for codegen lookups.

use crate::{NodeKey, SemanticError, SemanticResult, SymbolKind, TypeChecker};
use crate::type_inference::infer_field_type;
use axle_ast::{
    AxleType, Expression, ExpressionKind,
    Mutability,
};

/// Type inference implementation.
impl crate::Analyzer {
    /// Infer the type of an expression and record it in the type map.
    ///
    /// Returns the inferred [`AxleType`] for the expression, or a list of
    /// semantic errors if type inference fails. Stores the result in [`type_map`]
    /// using the expression's span start offset as the key, enabling later phases
    /// (safety analysis, code generation) to look up expression types without
    /// re-running full semantic analysis.
    pub(crate) fn infer_expr_type(&mut self, expr: &Expression) -> SemanticResult<AxleType> {
        let ty = self.infer_expr_type_inner(expr)?;

        // IMPORTANT: Only record types for "simple" expressions (literals, identifiers, function calls)
        // NOT for compound expressions (binary, unary, ternary, field access, method call) which may have
        // overlapping span.start values as their operands. Field access/method call types will be
        // computed on-the-fly in codegen or via the symbol table.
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
    pub(crate) fn infer_expr_type_no_record(&mut self, expr: &Expression) -> SemanticResult<AxleType> {
        self.infer_expr_type_inner(expr)
    }

    /// Inner dispatch for expression type inference (does not write type_map).
    fn infer_expr_type_inner(&mut self, expr: &Expression) -> SemanticResult<AxleType> {
        match &expr.kind {
            ExpressionKind::IntLiteral(_) => Ok(AxleType::I32),
            ExpressionKind::FloatLiteral(_) => Ok(AxleType::F64),
            ExpressionKind::StringLiteral(_) | ExpressionKind::StringInterpolation(_) => {
                Ok(AxleType::String)
            }
            ExpressionKind::BoolLiteral(_) => Ok(AxleType::Boolean),
            ExpressionKind::CharLiteral(_) => Ok(AxleType::Char),
            ExpressionKind::NullLiteral => Ok(AxleType::Nullable(Box::new(AxleType::Inferred))),
            ExpressionKind::Identifier(name) => {
                let sym = self.symbol_table.lookup(name);
                let symbol_type = sym
                    .map(|s| s.symbol_type)
                    .ok_or_else(|| vec![SemanticError::undefined_variable(name, expr.span)])?;
                // Record the identifier's type in type_map so codegen can find it
                // even if the identifier appears in different contexts
                self.type_map
                    .insert(NodeKey::new(expr.span.start), symbol_type.clone());
                Ok(symbol_type)
            }
            ExpressionKind::Binary { left, op, right } => {
                let left_type = self.infer_expr_type(left)?;
                let right_type = self.infer_expr_type(right)?;

                // Dispatcher: + operator is overloaded (addition vs concatenation)
                // Determine which based on operand types
                if matches!(op, axle_ast::BinaryOp::Add) {
                    crate::type_inference::check_add_op(&left_type, &right_type, expr.span)
                } else {
                    crate::type_inference::check_binary_op(&left_type, op, &right_type, expr.span)
                }
            }
            ExpressionKind::Ternary {
                condition,
                then_expr,
                else_expr,
            } => self.infer_ternary(condition, then_expr, else_expr),
            ExpressionKind::FunctionCall { callee, args, .. } => {
                self.infer_function_call(callee, args, expr.span)
            }
            ExpressionKind::Assignment { target, value } => {
                self.infer_assignment(target, value, expr.span)
            }
            ExpressionKind::FieldAccess { object, field } => {
                let obj_type = self.infer_expr_type(object)?;
                infer_field_type(field, &obj_type, &self.symbol_table, expr.span)
            }
            ExpressionKind::Unary { op, operand } => self.infer_unary(op, operand, expr.span),
            ExpressionKind::Match { value: _, arms } => self.infer_match(arms),
            ExpressionKind::ArrayInit(elements) => self.infer_array_init(elements, expr.span),
            ExpressionKind::Malloc { target_type, count } => self.infer_malloc(target_type, count),
            ExpressionKind::Await { future, .. } => {
                // Delegate to future's type; real async resolution deferred to phase 07.
                self.infer_expr_type(future)
            }
            ExpressionKind::New { class_name, args, .. } => {
                // Type-check constructor arguments
                for arg in args {
                    self.infer_expr_type(arg).map(|_| ())?;
                }
                // `new ClassName(args)` returns a pointer to the class
                Ok(AxleType::Pointer(Box::new(AxleType::Named {
                    name: class_name.clone(),
                    generic_args: vec![],
                })))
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
        condition: &Expression,
        then_expr: &Expression,
        else_expr: &Expression,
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
        let else_type = self.infer_expr_type(else_expr)?;

        // Verify that both branches have compatible types
        if !TypeChecker::is_assignable(&then_type, &else_type) {
            return Err(vec![SemanticError::new(
                crate::error::ErrorCode::E0001,
                format!("Ternary branches have incompatible types: {} vs {}", then_type, else_type),
                else_expr.span,
            )]);
        }
        Ok(then_type)
    }

    fn infer_function_call(
        &mut self,
        callee: &Expression,
        args: &[Expression],
        call_span: axle_ast::Span,
    ) -> SemanticResult<AxleType> {
        if let ExpressionKind::Identifier(func_name) = &callee.kind {
            return self.infer_named_call(func_name, args, callee.span, call_span);
        }

        // Complex callee (method call, closure call, etc.): type-check args for
        // errors but defer callee resolution to phase 05 method resolution.
        for arg in args {
            self.infer_expr_type(arg).map(|_| ())?;
        }
        Ok(AxleType::Inferred)
    }

    fn infer_named_call(
        &mut self,
        func_name: &str,
        args: &[Expression],
        callee_span: axle_ast::Span,
        call_span: axle_ast::Span,
    ) -> SemanticResult<AxleType> {
        if let Some(symbol) = self.symbol_table.lookup(func_name) {
            if let SymbolKind::Function {
                return_type,
                params,
                is_variadic,
                ..
            } = symbol.kind
            {
                // Check argument count unless function is variadic (print, println, etc.)
                if !is_variadic && args.len() != params.len() {
                    self.errors.push(SemanticError::wrong_argument_count(
                        params.len(),
                        args.len(),
                        call_span,
                    ));
                }
                for (i, arg) in args.iter().enumerate() {
                    let arg_type = self.infer_expr_type(arg)?;
                    if i < params.len() && !TypeChecker::is_assignable(&params[i], &arg_type) {
                        self.errors.push(SemanticError::type_mismatch(
                            format!(
                                "Argument {} type mismatch: expected {}, found {}",
                                i,
                                params[i],
                                arg_type
                            ),
                            arg.span,
                        ));
                    }
                }
                return Ok(*return_type);
            }
            // Imported symbol: callable with inferred return type (resolved at link time)
            if matches!(symbol.kind, SymbolKind::Import { .. }) {
                for arg in args {
                    self.infer_expr_type(arg).map(|_| ())?;
                }
                return Ok(AxleType::Inferred);
            }
            // Symbol exists but is not a function
            return Err(vec![SemanticError::new(
                crate::error::ErrorCode::E0001,
                format!("'{}' is not a function or import", func_name),
                callee_span,
            )]);
        }
        Err(vec![SemanticError::undefined_variable(
            func_name,
            callee_span,
        )])
    }

    fn infer_assignment(
        &mut self,
        target: &Expression,
        value: &Expression,
        assign_span: axle_ast::Span,
    ) -> SemanticResult<AxleType> {
        match &target.kind {
            ExpressionKind::Identifier(name) => {
                if let Some(symbol) = self.symbol_table.lookup(name) {
                    if symbol.mutability == Mutability::Const {
                        return Err(vec![SemanticError::new(
                            crate::error::ErrorCode::E0004,
                            format!("Cannot assign to immutable variable '{}'", name),
                            assign_span,
                        )]);
                    }
                }
            }
            ExpressionKind::FieldAccess { object, field } => {
                // Infer the object type and field type to ensure compatibility
                let obj_type = self.infer_expr_type(object)?;
                let _field_type = infer_field_type(field, &obj_type, &self.symbol_table, target.span)?;
                // Field assignment is mutable by nature (fields are always assignable if they exist)
            }
            _ => {
                // Other lvalue forms (array indexing, etc.) deferred to phase 05
            }
        }
        self.infer_expr_type(value)
    }

    fn infer_unary(
        &mut self,
        op: &axle_ast::UnaryOp,
        operand: &Expression,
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
    fn infer_match(&mut self, arms: &[axle_ast::MatchArm]) -> SemanticResult<AxleType> {
        if arms.is_empty() {
            return Ok(AxleType::Inferred);
        }
        let first_arm_type = self.infer_expr_type(&arms[0].body)?;
        for arm in arms.iter().skip(1) {
            let arm_type = self.infer_expr_type(&arm.body)?;
            // Match arms must have compatible types (use assignability to allow some promotion)
            if arm_type != first_arm_type && !TypeChecker::is_assignable(&first_arm_type, &arm_type) {
                self.errors.push(SemanticError::type_mismatch(
                    format!(
                        "Match arm type mismatch: expected {}, found {}",
                        first_arm_type,
                        arm_type
                    ),
                    arm.span,
                ));
            }
        }
        Ok(first_arm_type)
    }

    /// Infer the type of an array literal from its elements.
    fn infer_array_init(
        &mut self,
        elements: &[Expression],
        array_span: axle_ast::Span,
    ) -> SemanticResult<AxleType> {
        if elements.is_empty() {
            return Ok(AxleType::Array {
                element_type: Box::new(AxleType::Inferred),
                size: None,
            });
        }

        let elem_type = self.infer_expr_type(&elements[0])?;
        for elem in elements.iter().skip(1) {
            let ty = self.infer_expr_type(elem)?;
            if !TypeChecker::is_assignable(&elem_type, &ty) {
                self.errors.push(SemanticError::type_mismatch(
                    format!(
                        "Array element type mismatch: expected {}, found {}",
                        elem_type,
                        ty
                    ),
                    elem.span,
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
        count: &Expression,
    ) -> SemanticResult<AxleType> {
        let count_type = self.infer_expr_type(count)?;
        if !TypeChecker::is_numeric(&count_type) {
            return Err(vec![SemanticError::type_mismatch(
                "Malloc count must be numeric",
                count.span,
            )]);
        }
        Ok(AxleType::Pointer(Box::new(target_type.clone())))
    }

}

//! Type inference for expressions and statements.
//!
//! Contains all expression type inference helpers (infer_expr_type, check_binary_op, etc.)
//! and Pass 3 which walks the AST to populate the type_map for codegen lookups.

use crate::{NodeKey, ScopeKind, SemanticError, SemanticResult, Symbol, SymbolKind, TypeChecker};
use crate::type_inference::infer_field_type;
use axle_ast::{
    AxleType, BinaryOp, Block, DeclarationKind, Expression, ExpressionKind,
    Mutability, Program, Statement, StatementKind,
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
        // NOT for compound expressions (binary, unary, ternary, field access) which may have overlapping
        // span.start values as their operands. Field access types will be computed on-the-fly in codegen.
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

    /// Check expression types for errors WITHOUT modifying type_map.
    /// Used by Phase 3 to avoid overwriting Phase 2's type_map entries.
    fn check_expr_type_errors(&mut self, expr: &Expression) -> SemanticResult<AxleType> {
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
                self.check_binary_op(&left_type, op, &right_type, expr.span)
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
        // Type-check the else branch for errors even though the result type
        // is taken from the then branch (full unification is phase 05).
        self.infer_expr_type(else_expr).map(|_| ())?;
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
                ..
            } = symbol.kind
            {
                if args.len() != params.len() {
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
            if !TypeChecker::is_assignable(&first_arm_type, &arm_type) {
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

    /// Check binary operator compatibility and return result type
    fn check_binary_op(
        &mut self,
        left: &AxleType,
        op: &BinaryOp,
        right: &AxleType,
        span: axle_ast::Span,
    ) -> SemanticResult<AxleType> {
        match op {
            BinaryOp::Add => self.check_arithmetic_op(left, right, span),
            BinaryOp::Sub | BinaryOp::Mul | BinaryOp::Div | BinaryOp::Mod => {
                self.check_other_arithmetic_op(left, right, span)
            }
            BinaryOp::Eq | BinaryOp::NotEq => self.check_equality_op(left, right, span),
            BinaryOp::Less | BinaryOp::LessEq | BinaryOp::Greater | BinaryOp::GreaterEq => {
                self.check_comparison_op(left, right, span)
            }
            BinaryOp::And | BinaryOp::Or => self.check_logical_op(left, right, span),
            _ => Ok(AxleType::Inferred),
        }
    }

    fn check_arithmetic_op(
        &self,
        left: &AxleType,
        right: &AxleType,
        span: axle_ast::Span,
    ) -> SemanticResult<AxleType> {
        let left_norm = TypeChecker::normalize(left);
        let right_norm = TypeChecker::normalize(right);

        // String + String = concatenation
        if left_norm == AxleType::String && right_norm == AxleType::String {
            return Ok(AxleType::String);
        }
        // Numeric addition (allow Inferred since it can be any type)
        let left_is_numeric =
            TypeChecker::is_numeric(&left_norm) || matches!(left_norm, AxleType::Inferred);
        let right_is_numeric =
            TypeChecker::is_numeric(&right_norm) || matches!(right_norm, AxleType::Inferred);
        if left_is_numeric && right_is_numeric {
            // Prefer the non-inferred type
            if matches!(left_norm, AxleType::Inferred) {
                return Ok(right_norm);
            }
            if matches!(right_norm, AxleType::Inferred) {
                return Ok(left_norm);
            }
            return Ok(TypeChecker::promote_numeric(&left_norm, &right_norm));
        }
        Err(vec![SemanticError::type_mismatch(
            "Arithmetic operator requires numeric or string types",
            span,
        )])
    }

    fn check_other_arithmetic_op(
        &self,
        left: &AxleType,
        right: &AxleType,
        span: axle_ast::Span,
    ) -> SemanticResult<AxleType> {
        let left_is_numeric = TypeChecker::is_numeric(left) || matches!(left, AxleType::Inferred);
        let right_is_numeric =
            TypeChecker::is_numeric(right) || matches!(right, AxleType::Inferred);
        if !left_is_numeric || !right_is_numeric {
            return Err(vec![SemanticError::type_mismatch(
                "Arithmetic operator requires numeric types",
                span,
            )]);
        }
        // Prefer the non-inferred type
        if matches!(left, AxleType::Inferred) {
            return Ok(right.clone());
        }
        if matches!(right, AxleType::Inferred) {
            return Ok(left.clone());
        }
        Ok(TypeChecker::promote_numeric(left, right))
    }

    fn check_equality_op(
        &self,
        left: &AxleType,
        right: &AxleType,
        span: axle_ast::Span,
    ) -> SemanticResult<AxleType> {
        if !TypeChecker::are_comparable(left, right) {
            return Err(vec![SemanticError::type_mismatch(
                "Cannot compare incompatible types",
                span,
            )]);
        }
        Ok(AxleType::Boolean)
    }

    fn check_comparison_op(
        &self,
        left: &AxleType,
        right: &AxleType,
        span: axle_ast::Span,
    ) -> SemanticResult<AxleType> {
        if !TypeChecker::is_ordered(left) || !TypeChecker::is_ordered(right) {
            return Err(vec![SemanticError::type_mismatch(
                "Comparison requires ordered types",
                span,
            )]);
        }
        Ok(AxleType::Boolean)
    }

    fn check_logical_op(
        &self,
        left: &AxleType,
        right: &AxleType,
        span: axle_ast::Span,
    ) -> SemanticResult<AxleType> {
        let left_norm = TypeChecker::normalize(left);
        let right_norm = TypeChecker::normalize(right);

        if left_norm != AxleType::Boolean || right_norm != AxleType::Boolean {
            return Err(vec![SemanticError::type_mismatch(
                "Logical operator requires bool types",
                span,
            )]);
        }
        Ok(AxleType::Boolean)
    }

    /// Pass 3 — Type inference for expressions without explicit type annotations.
    ///
    /// Walks the entire AST to infer and record types for expressions, especially
    /// variable initializers that lack explicit type annotations.
    pub(crate) fn infer_types(&mut self, program: &Program) -> SemanticResult<()> {
        for decl in &program.declarations {
            if let DeclarationKind::Function(func) = &decl.kind {
                self.infer_function_types(func)?;
            }
        }

        Ok(())
    }

    /// Infer types in a function body: walk all statements and infer expression types.
    /// NOTE: Does NOT exit scope - scopes remain open for codegen to access symbols.
    fn infer_function_types(&mut self, func: &axle_ast::FunctionDecl) -> SemanticResult<()> {
        self.symbol_table.enter_function_scope(func.name.clone());
        if let Err(e) = self.register_function_params_lenient(func) {
            self.errors.extend(e);
        }
        self.infer_block_types(&func.body)?;
        // Do not exit: scopes remain open across passes so codegen can resolve symbols
        Ok(())
    }

    /// Infer types in all statements within a block.
    /// NOTE: Does NOT exit scope - scopes remain open for codegen.
    fn infer_block_types(&mut self, block: &Block) -> SemanticResult<()> {
        self.symbol_table.enter_scope(ScopeKind::Block);
        for stmt in &block.statements {
            self.infer_statement_types(stmt)?;
        }
        // NOTE: Do NOT call exit_scope() - scopes remain open for codegen
        Ok(())
    }

    /// Infer types in a while loop.
    fn infer_while_loop(
        &mut self,
        condition: &Expression,
        body: &Block,
    ) -> SemanticResult<()> {
        // Infer condition type first (at parent scope level)
        if let Err(e) = self.infer_expr_type(condition) {
            self.errors.extend(e);
        }

        self.symbol_table.enter_scope(ScopeKind::Loop);
        let result = self.infer_block_types(body);
        self.symbol_table.exit_scope();
        result
    }

    /// Infer types in a do-while loop.
    fn infer_do_while_loop(
        &mut self,
        body: &Block,
        condition: &Expression,
    ) -> SemanticResult<()> {
        self.symbol_table.enter_scope(ScopeKind::Loop);
        let result = self.infer_block_types(body);
        self.symbol_table.exit_scope();

        // Infer condition type after body (at parent scope level)
        if let Err(e) = self.infer_expr_type(condition) {
            self.errors.extend(e);
        }

        result
    }

    /// Infer types in an if statement with optional else/else-if branches.
    fn infer_if(
        &mut self,
        condition: &Expression,
        then_block: &Block,
        else_block: &Option<Block>,
        else_if: &Option<Box<Statement>>,
    ) -> SemanticResult<()> {
        // Infer condition type first
        if let Err(e) = self.infer_expr_type(condition) {
            self.errors.extend(e);
        }

        self.infer_block_types(then_block)?;
        if let Some(else_blk) = else_block {
            self.infer_block_types(else_blk)?;
        }
        if let Some(else_if_stmt) = else_if {
            self.infer_statement_types(else_if_stmt)?;
        }
        Ok(())
    }

    /// Infer types in a C-style for loop.
    fn infer_for_loop(
        &mut self,
        init: &Option<Box<Statement>>,
        condition: &Option<Expression>,
        update: &Option<Expression>,
        body: &Block,
    ) -> SemanticResult<()> {
        self.symbol_table.enter_scope(ScopeKind::Loop);

        if let Some(init_stmt) = init {
            self.infer_statement_types(init_stmt)?;
        }

        if let Some(cond) = condition {
            if let Err(e) = self.infer_expr_type(cond) {
                self.errors.extend(e);
            }
        }

        if let Some(upd) = update {
            if let Err(e) = self.infer_expr_type(upd) {
                self.errors.extend(e);
            }
        }

        let result = self.infer_block_types(body);
        self.symbol_table.exit_scope();
        result
    }

    /// Infer types in a switch statement.
    fn infer_switch(
        &mut self,
        value: &Expression,
        cases: &[axle_ast::SwitchCase],
        default: &Option<Block>,
    ) -> SemanticResult<()> {
        // Infer switch value type
        if let Err(e) = self.infer_expr_type(value) {
            self.errors.extend(e);
        }

        for case in cases {
            self.infer_block_types(&case.body)?;
        }
        if let Some(default_block) = default {
            self.infer_block_types(default_block)?;
        }
        Ok(())
    }

    /// Infer types for a for-of or for-in loop.
    /// Registers loop variables into scope to match pass 2 behavior.
    fn infer_for_iter(
        &mut self,
        pattern: &axle_ast::pattern::ForPattern,
        iterable: &axle_ast::Expression,
        body: &Block,
    ) -> SemanticResult<()> {
        self.symbol_table.enter_scope(ScopeKind::Loop);

        // Infer iterable and element type
        let iterable_type = self.infer_expr_type(iterable)?;

        // Extract element type from iterable (shared with type_check.rs)
        let element_type = self.infer_iter_element_type(iterable, iterable_type)?;

        // Register loop variables (same as check_for_iter)
        match pattern {
            axle_ast::pattern::ForPattern::Identifier(name) => {
                self.symbol_table.define_if_absent(Symbol {
                    name: name.clone(),
                    kind: SymbolKind::Variable,
                    symbol_type: element_type,
                    span: iterable.span,
                    mutability: Mutability::Mutable,
                    is_shared: false,
                    is_initialized: true,
                });
            }
            axle_ast::pattern::ForPattern::Destructure(names) => {
                for name in names {
                    self.symbol_table.define_if_absent(Symbol {
                        name: name.clone(),
                        kind: SymbolKind::Variable,
                        symbol_type: element_type.clone(),
                        span: iterable.span,
                        mutability: Mutability::Mutable,
                        is_shared: false,
                        is_initialized: true,
                    });
                }
            }
        }

        let result = self.infer_block_types(body);
        // Loop scope is closed (unlike block scope) because loop variables are strictly loop-scoped
        self.symbol_table.exit_scope();
        result
    }

    /// Dispatch a single statement to its type inference handler.
    ///
    /// Error handling policy: Sub-expression errors are accumulated (continue, report all),
    /// but block/control-flow errors propagate immediately to fail fast on structural issues.
    fn infer_statement_types(&mut self, stmt: &Statement) -> SemanticResult<()> {
        match &stmt.kind {
            StatementKind::VariableDecl(v) => {
                // Infer initializer types only; symbols already defined in Pass 2
                if let Some(initializer) = &v.initializer {
                    if let Err(e) = self.infer_expr_type(initializer) {
                        self.errors.extend(e);
                    }
                }
                Ok(())
            }
            StatementKind::Block(block) => self.infer_block_types(block),
            StatementKind::Expression(expr) => {
                if let Err(e) = self.check_expr_type_errors(expr) {
                    self.errors.extend(e);
                }
                Ok(())
            }
            StatementKind::Return(expr_opt) => {
                if let Some(expr) = expr_opt {
                    if let Err(e) = self.check_expr_type_errors(expr) {
                        self.errors.extend(e);
                    }
                }
                Ok(())
            }
            StatementKind::Throw(expr) => {
                if let Err(e) = self.infer_expr_type(expr) {
                    self.errors.extend(e);
                }
                Ok(())
            }
            // Nested blocks and loops: recurse into their bodies and conditions to infer types within
            StatementKind::While { condition, body } => {
                self.infer_while_loop(condition, body)
            }
            StatementKind::DoWhile { body, condition } => {
                self.infer_do_while_loop(body, condition)
            }
            StatementKind::If {
                condition,
                then_block,
                else_block,
                else_if,
            } => self.infer_if(condition, then_block, else_block, else_if),
            StatementKind::ForLoop {
                init,
                condition,
                update,
                body,
            } => self.infer_for_loop(init, condition, update, body),
            StatementKind::ForOf { pattern, iterable, body }
            | StatementKind::ForIn { pattern, iterable, body } => {
                self.infer_for_iter(pattern, iterable, body)
            }
            StatementKind::Switch { value, cases, default } => {
                self.infer_switch(value, cases, default)
            }
            StatementKind::Match { .. }
            | StatementKind::TryCatch { .. }
            | StatementKind::TryResources { .. }
            | StatementKind::Synchronized { .. } => {
                // Complex structures: recursion into blocks requires better pattern matching
                // For now, these are deferred to phase 05 when full CFG is available
                Ok(())
            }
            // All other statements: no recursion needed
            _ => Ok(()),
        }
    }

    /// Pass 4 — Exception flow checking.
    ///
    /// Validates that every `throw` in a function body is either caught by an
    /// enclosing `try/catch` or declared in the function's `throws` clause.
    /// Not yet implemented; scheduled for phase 12.
    pub(crate) fn check_exceptions(&mut self, _program: &Program) -> SemanticResult<()> {
        // TODO(12-EXCEPTIONS.md): Implement exception flow analysis — check throws/catches are balanced
        Ok(())
    }
}

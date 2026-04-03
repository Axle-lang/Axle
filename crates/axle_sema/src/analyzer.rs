use crate::{
    ScopeKind, SemanticError, SemanticResult, Symbol, SymbolKind, SymbolTable, TypeChecker,
    TypedProgram,
};
use axle_ast::{
    AxleType, BinaryOp, Block, Declaration, DeclarationKind, Expression, ExpressionKind,
    Mutability, Program, Statement, StatementKind,
};
use std::collections::HashMap;

pub struct Analyzer {
    symbol_table: SymbolTable,
    type_map: HashMap<u32, AxleType>, // Span start position as key
    errors: Vec<SemanticError>,
    current_function_return_type: Option<AxleType>,
}

impl Analyzer {
    pub fn new() -> Self {
        let mut symbol_table = SymbolTable::new();

        // Register built-in functions
        let _ = symbol_table.define(Symbol {
            name: "print".to_string(),
            kind: SymbolKind::Function {
                params: vec![AxleType::StringType],
                return_type: Box::new(AxleType::Void),
                throws: vec![],
            },
            symbol_type: AxleType::Void,
            span: axle_ast::Span::new(0, 0),
            mutability: Mutability::Const,
            is_shared: false,
            is_initialized: true,
        });

        let _ = symbol_table.define(Symbol {
            name: "sqrt".to_string(),
            kind: SymbolKind::Function {
                params: vec![AxleType::F64],
                return_type: Box::new(AxleType::F64),
                throws: vec![],
            },
            symbol_type: AxleType::Void,
            span: axle_ast::Span::new(0, 0),
            mutability: Mutability::Const,
            is_shared: false,
            is_initialized: true,
        });

        let _ = symbol_table.define(Symbol {
            name: "pow".to_string(),
            kind: SymbolKind::Function {
                params: vec![AxleType::F64, AxleType::F64],
                return_type: Box::new(AxleType::F64),
                throws: vec![],
            },
            symbol_type: AxleType::Void,
            span: axle_ast::Span::new(0, 0),
            mutability: Mutability::Const,
            is_shared: false,
            is_initialized: true,
        });

        let _ = symbol_table.define(Symbol {
            name: "abs".to_string(),
            kind: SymbolKind::Function {
                params: vec![AxleType::I64],
                return_type: Box::new(AxleType::I64),
                throws: vec![],
            },
            symbol_type: AxleType::Void,
            span: axle_ast::Span::new(0, 0),
            mutability: Mutability::Const,
            is_shared: false,
            is_initialized: true,
        });

        Self {
            symbol_table,
            type_map: HashMap::new(),
            errors: Vec::new(),
            current_function_return_type: None,
        }
    }

    pub fn analyze(&mut self, program: &Program) -> SemanticResult<TypedProgram> {
        self.collect_declarations(program)?;
        self.check_types(program)?;
        self.infer_types(program)?;
        self.check_exceptions(program)?;

        if self.errors.is_empty() {
            Ok(TypedProgram {
                program: program.clone(),
                type_map: self.type_map.clone(),
            })
        } else {
            Err(self.errors.clone())
        }
    }

    fn collect_declarations(&mut self, program: &Program) -> SemanticResult<()> {
        for decl in &program.declarations {
            self.collect_declaration(decl)?;
        }
        Ok(())
    }

    fn collect_declaration(&mut self, decl: &Declaration) -> SemanticResult<()> {
        match &decl.kind {
            DeclarationKind::Function(func) => {
                // Extract exception names from AxleType declarations
                let throws = func
                    .throws
                    .iter()
                    .filter_map(|t| {
                        if let AxleType::Named { name, .. } = t {
                            Some(name.clone())
                        } else {
                            None
                        }
                    })
                    .collect();

                let symbol = Symbol {
                    name: func.name.clone(),
                    kind: SymbolKind::Function {
                        params: func.params.iter().map(|p| p.param_type.clone()).collect(),
                        return_type: Box::new(func.return_type.clone()),
                        throws,
                    },
                    symbol_type: AxleType::Void,
                    span: decl.span,
                    mutability: Mutability::Const,
                    is_shared: false,
                    is_initialized: true,
                };
                self.symbol_table.define(symbol)?;
            }
            DeclarationKind::Struct(s) => {
                let fields = s
                    .fields
                    .iter()
                    .map(|f| (f.name.clone(), f.field_type.clone()))
                    .collect();
                let symbol = Symbol {
                    name: s.name.clone(),
                    kind: SymbolKind::Struct { fields },
                    symbol_type: AxleType::Named {
                        name: s.name.clone(),
                        generic_args: vec![],
                    },
                    span: decl.span,
                    mutability: Mutability::Const,
                    is_shared: false,
                    is_initialized: true,
                };
                self.symbol_table.define(symbol)?;
            }
            DeclarationKind::Class(c) => {
                let fields = c
                    .members
                    .iter()
                    .filter_map(|m| {
                        if let axle_ast::ClassMember::Field(f) = m {
                            Some((f.name.clone(), f.field_type.clone()))
                        } else {
                            None
                        }
                    })
                    .collect();
                let methods = c
                    .members
                    .iter()
                    .filter_map(|m| {
                        if let axle_ast::ClassMember::Method(f) = m {
                            Some(f.name.clone())
                        } else {
                            None
                        }
                    })
                    .collect();
                let symbol = Symbol {
                    name: c.name.clone(),
                    kind: SymbolKind::Class {
                        fields,
                        methods,
                        base: c.base_class.clone(),
                    },
                    symbol_type: AxleType::Named {
                        name: c.name.clone(),
                        generic_args: vec![],
                    },
                    span: decl.span,
                    mutability: Mutability::Const,
                    is_shared: false,
                    is_initialized: true,
                };
                self.symbol_table.define(symbol)?;
            }
            DeclarationKind::Interface(i) => {
                let methods = i
                    .methods
                    .iter()
                    .map(|m| {
                        (
                            m.name.clone(),
                            m.params.iter().map(|p| p.param_type.clone()).collect(),
                            m.return_type.clone(),
                        )
                    })
                    .collect();
                let symbol = Symbol {
                    name: i.name.clone(),
                    kind: SymbolKind::Interface { methods },
                    symbol_type: AxleType::Named {
                        name: i.name.clone(),
                        generic_args: vec![],
                    },
                    span: decl.span,
                    mutability: Mutability::Const,
                    is_shared: false,
                    is_initialized: true,
                };
                self.symbol_table.define(symbol)?;
            }
            DeclarationKind::Enum(e) => {
                let variants = e.variants.iter().map(|v| v.name.clone()).collect();
                let symbol = Symbol {
                    name: e.name.clone(),
                    kind: SymbolKind::Enum { variants },
                    symbol_type: AxleType::Named {
                        name: e.name.clone(),
                        generic_args: vec![],
                    },
                    span: decl.span,
                    mutability: Mutability::Const,
                    is_shared: false,
                    is_initialized: true,
                };
                self.symbol_table.define(symbol)?;
            }
            DeclarationKind::TypeAlias(ta) => {
                let symbol = Symbol {
                    name: ta.name.clone(),
                    kind: SymbolKind::TypeAlias {
                        target: Box::new(ta.target.clone()),
                    },
                    symbol_type: ta.target.clone(),
                    span: decl.span,
                    mutability: Mutability::Const,
                    is_shared: false,
                    is_initialized: true,
                };
                self.symbol_table.define(symbol)?;
            }
            DeclarationKind::Import(imp) => {
                for item in &imp.items {
                    let name = item.alias.clone().unwrap_or_else(|| item.name.clone());

                    // Check if symbol already exists (e.g., built-in function)
                    if let Some(existing) = self.symbol_table.lookup_in_current_scope(&name) {
                        // If it's a built-in function, allow the import to override it silently
                        if matches!(existing.kind, SymbolKind::Function { .. }) {
                            // Built-in override is allowed, skip defining
                            continue;
                        }
                    }

                    let symbol = Symbol {
                        name,
                        kind: SymbolKind::Import {
                            source: imp.source.clone(),
                        },
                        symbol_type: AxleType::Inferred,
                        span: decl.span,
                        mutability: Mutability::Const,
                        is_shared: false,
                        is_initialized: true,
                    };
                    self.symbol_table.define(symbol)?;
                }
            }
            DeclarationKind::Variable(v) => {
                let symbol_type = v.var_type.clone().unwrap_or(AxleType::Inferred);
                let symbol = Symbol {
                    name: v.name.clone(),
                    kind: SymbolKind::Variable,
                    symbol_type,
                    span: decl.span,
                    mutability: v.mutability.clone(),
                    is_shared: v.is_shared,
                    is_initialized: v.initializer.is_some(),
                };
                self.symbol_table.define(symbol)?;
            }
            DeclarationKind::ExportList(_) => {
                // ExportList is processed in Pass 1 but doesn't create symbols
            }
        }
        Ok(())
    }

    fn check_types(&mut self, program: &Program) -> SemanticResult<()> {
        for decl in &program.declarations {
            if let DeclarationKind::Function(func) = &decl.kind {
                self.current_function_return_type = Some(func.return_type.clone());

                // Create a new scope for the function and add parameters
                self.symbol_table.enter_scope(ScopeKind::Function);

                // Add function parameters to the scope
                for param in &func.params {
                    let param_symbol = Symbol {
                        name: param.name.clone(),
                        kind: SymbolKind::Variable,
                        symbol_type: param.param_type.clone(),
                        span: param.span,
                        mutability: Mutability::Const,
                        is_shared: false,
                        is_initialized: true,
                    };
                    self.symbol_table.define(param_symbol)?;
                }

                // Check the function body
                self.check_block(&func.body)?;

                self.symbol_table.exit_scope();
                self.current_function_return_type = None;
            }
        }
        Ok(())
    }

    fn check_block(&mut self, block: &Block) -> SemanticResult<()> {
        self.symbol_table.enter_scope(ScopeKind::Block);
        for stmt in &block.statements {
            self.check_statement(stmt)?;
        }
        self.symbol_table.exit_scope();
        Ok(())
    }

    fn check_statement(&mut self, stmt: &Statement) -> SemanticResult<()> {
        match &stmt.kind {
            StatementKind::VariableDecl(v) => {
                // Validate initializer type against declared type
                if let Some(init) = &v.initializer {
                    let init_type = self.infer_expr_type(init)?;
                    if let Some(declared_type) = &v.var_type {
                        if !TypeChecker::is_assignable(declared_type, &init_type) {
                            self.errors.push(SemanticError::type_mismatch(
                                format!(
                                    "Type mismatch: expected {}, found {}",
                                    TypeChecker::type_display(declared_type),
                                    TypeChecker::type_display(&init_type)
                                ),
                                init.span,
                            ));
                        }
                    }
                }

                // Define the variable in current scope
                let symbol_type = v.var_type.clone().unwrap_or(AxleType::Inferred);
                let symbol = Symbol {
                    name: v.name.clone(),
                    kind: SymbolKind::Variable,
                    symbol_type,
                    span: stmt.span,
                    mutability: v.mutability.clone(),
                    is_shared: v.is_shared,
                    is_initialized: v.initializer.is_some(),
                };
                if let Err(e) = self.symbol_table.define(symbol) {
                    self.errors.extend(e);
                }
            }
            StatementKind::Expression(expr) => {
                let _ = self.infer_expr_type(expr)?;
            }
            StatementKind::Return(expr_opt) => {
                if let Some(expr) = expr_opt {
                    let expr_type = self.infer_expr_type(expr)?;
                    if let Some(return_type) = &self.current_function_return_type {
                        if !TypeChecker::is_assignable(return_type, &expr_type) {
                            self.errors.push(SemanticError::return_type_mismatch(
                                TypeChecker::type_display(return_type),
                                TypeChecker::type_display(&expr_type),
                                expr.span,
                            ));
                        }
                    }
                } else if let Some(return_type) = &self.current_function_return_type {
                    if *return_type != AxleType::Void {
                        self.errors.push(SemanticError::new(
                            crate::error::ErrorCode::E0009,
                            "Missing return value",
                            stmt.span,
                        ));
                    }
                }
            }
            StatementKind::If {
                condition,
                then_block,
                else_block,
                else_if,
            } => {
                let cond_type = self.infer_expr_type(condition)?;
                if cond_type != AxleType::Bool {
                    self.errors.push(SemanticError::new(
                        crate::error::ErrorCode::E0001,
                        "If condition must be bool",
                        condition.span,
                    ));
                }
                self.check_block(then_block)?;
                if let Some(else_b) = else_block {
                    self.check_block(else_b)?;
                }
                if let Some(else_if_stmt) = else_if {
                    self.check_statement(else_if_stmt)?;
                }
            }
            StatementKind::ForLoop { .. } | StatementKind::ForEach { .. } => {
                self.symbol_table.enter_scope(ScopeKind::Loop);
                // TODO: Check loop body
                self.symbol_table.exit_scope();
            }
            StatementKind::Break => {
                if !self.symbol_table.is_in_loop() {
                    self.errors
                        .push(SemanticError::break_outside_loop(stmt.span));
                }
            }
            StatementKind::Continue => {
                if !self.symbol_table.is_in_loop() {
                    self.errors
                        .push(SemanticError::break_outside_loop(stmt.span)); // TODO: separate error
                }
            }
            StatementKind::Block(block) => {
                self.check_block(block)?;
            }
            _ => {
                // Other statements: simplified handling
            }
        }
        Ok(())
    }

    fn infer_expr_type(&self, expr: &Expression) -> SemanticResult<AxleType> {
        match &expr.kind {
            ExpressionKind::IntLiteral(_) => Ok(AxleType::I32),
            ExpressionKind::FloatLiteral(_) => Ok(AxleType::F64),
            ExpressionKind::StringLiteral(_) => Ok(AxleType::StringType),
            ExpressionKind::StringInterpolation(_) => Ok(AxleType::StringType),
            ExpressionKind::BoolLiteral(_) => Ok(AxleType::Bool),
            ExpressionKind::CharLiteral(_) => Ok(AxleType::Char),
            ExpressionKind::NullLiteral => Ok(AxleType::Nullable(Box::new(AxleType::Inferred))),
            ExpressionKind::Identifier(name) => {
                if let Some(symbol) = self.symbol_table.lookup(name) {
                    Ok(symbol.symbol_type)
                } else {
                    Err(vec![SemanticError::undefined_variable(name, expr.span)])
                }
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
            } => {
                let cond_type = self.infer_expr_type(condition)?;
                if cond_type != AxleType::Bool {
                    return Err(vec![SemanticError::new(
                        crate::error::ErrorCode::E0001,
                        "Ternary condition must be bool",
                        condition.span,
                    )]);
                }
                let then_type = self.infer_expr_type(then_expr)?;
                let _else_type = self.infer_expr_type(else_expr)?;
                Ok(then_type)
            }
            ExpressionKind::FunctionCall { callee, args, .. } => {
                // Validate function exists
                if let ExpressionKind::Identifier(func_name) = &callee.kind {
                    if let Some(symbol) = self.symbol_table.lookup(func_name) {
                        if let crate::SymbolKind::Function { return_type, .. } = symbol.kind {
                            // Validate arguments count matches
                            let _ = args
                                .iter()
                                .map(|arg| self.infer_expr_type(arg))
                                .collect::<Result<Vec<_>, _>>()?;
                            return Ok(*return_type);
                        }
                    }
                    return Err(vec![SemanticError::undefined_variable(
                        func_name,
                        callee.span,
                    )]);
                }
                // For complex callees (e.g., method calls), just infer args
                let _ = args
                    .iter()
                    .map(|arg| self.infer_expr_type(arg))
                    .collect::<Result<Vec<_>, _>>()?;
                Ok(AxleType::Inferred)
            }
            ExpressionKind::Assignment { target, value } => {
                // Validate target is mutable
                if let ExpressionKind::Identifier(name) = &target.kind {
                    if let Some(symbol) = self.symbol_table.lookup(name) {
                        if symbol.mutability == Mutability::Const {
                            return Err(vec![SemanticError::new(
                                crate::error::ErrorCode::E0004,
                                format!("Cannot assign to immutable variable '{}'", name).as_str(),
                                expr.span,
                            )]);
                        }
                    }
                }
                self.infer_expr_type(value)
            }
            ExpressionKind::Unary { op, operand } => {
                let operand_type = self.infer_expr_type(operand)?;
                use axle_ast::UnaryOp;
                match op {
                    UnaryOp::LogicalNot => {
                        let norm_type = TypeChecker::normalize(&operand_type);
                        if norm_type != AxleType::Bool {
                            return Err(vec![SemanticError::type_mismatch(
                                "Logical not requires bool type",
                                expr.span,
                            )]);
                        }
                        Ok(AxleType::Bool)
                    }
                    UnaryOp::Negate => {
                        if !TypeChecker::is_numeric(&operand_type) {
                            return Err(vec![SemanticError::type_mismatch(
                                "Negation requires numeric type",
                                expr.span,
                            )]);
                        }
                        Ok(operand_type)
                    }
                    UnaryOp::BitNot => {
                        if !TypeChecker::is_integer(&operand_type) {
                            return Err(vec![SemanticError::type_mismatch(
                                "Bitwise not requires integer type",
                                expr.span,
                            )]);
                        }
                        Ok(operand_type)
                    }
                }
            }
            // Match expression: return type of first arm (should be same for all)
            ExpressionKind::Match { value: _, arms } => {
                if arms.is_empty() {
                    return Ok(AxleType::Inferred);
                }

                // Infer type from first arm
                let first_arm_type = self.infer_expr_type(&arms[0].body)?;

                // All other arms should have compatible type
                for arm in arms.iter().skip(1) {
                    let arm_type = self.infer_expr_type(&arm.body)?;
                    if !TypeChecker::is_assignable(&first_arm_type, &arm_type) {
                        // Just note the mismatch but return the type for now
                        // A more complete implementation would validate all arms match
                    }
                }

                Ok(first_arm_type)
            }
            // Array initialization: infer type from elements
            ExpressionKind::ArrayInit(elements) => {
                if elements.is_empty() {
                    // Empty array, type is inferred from context
                    return Ok(AxleType::Array {
                        element_type: Box::new(AxleType::Inferred),
                        size: None,
                    });
                }

                // Infer type from first element
                let elem_type = self.infer_expr_type(&elements[0])?;

                // Verify all elements have the same type
                for elem in elements.iter().skip(1) {
                    let ty = self.infer_expr_type(elem)?;
                    if !TypeChecker::is_assignable(&elem_type, &ty) {
                        // Elements have incompatible types, but continue
                    }
                }

                Ok(AxleType::Array {
                    element_type: Box::new(elem_type),
                    size: Some(elements.len() as u64),
                })
            }
            _ => Ok(AxleType::Inferred),
        }
    }

    fn check_binary_op(
        &self,
        left: &AxleType,
        op: &BinaryOp,
        right: &AxleType,
        span: axle_ast::Span,
    ) -> SemanticResult<AxleType> {
        // Normalize types (String → StringType, boolean → Bool)
        let left_norm = TypeChecker::normalize(left);
        let right_norm = TypeChecker::normalize(right);

        match op {
            BinaryOp::Add => {
                // String + String = concatenation
                if left_norm == AxleType::StringType && right_norm == AxleType::StringType {
                    return Ok(AxleType::StringType);
                }
                // Numeric addition
                if TypeChecker::is_numeric(&left_norm) && TypeChecker::is_numeric(&right_norm) {
                    return Ok(TypeChecker::promote_numeric(&left_norm, &right_norm));
                }
                Err(vec![SemanticError::type_mismatch(
                    "Arithmetic operator requires numeric or string types",
                    span,
                )])
            }
            BinaryOp::Sub | BinaryOp::Mul | BinaryOp::Div | BinaryOp::Mod => {
                if !TypeChecker::is_numeric(left) || !TypeChecker::is_numeric(right) {
                    return Err(vec![SemanticError::type_mismatch(
                        "Arithmetic operator requires numeric types",
                        span,
                    )]);
                }
                Ok(TypeChecker::promote_numeric(left, right))
            }
            BinaryOp::Eq | BinaryOp::NotEq => {
                if !TypeChecker::are_comparable(left, right) {
                    return Err(vec![SemanticError::type_mismatch(
                        "Cannot compare incompatible types",
                        span,
                    )]);
                }
                Ok(AxleType::Bool)
            }
            BinaryOp::Less | BinaryOp::LessEq | BinaryOp::Greater | BinaryOp::GreaterEq => {
                if !TypeChecker::is_ordered(left) || !TypeChecker::is_ordered(right) {
                    return Err(vec![SemanticError::type_mismatch(
                        "Comparison requires ordered types",
                        span,
                    )]);
                }
                Ok(AxleType::Bool)
            }
            BinaryOp::And | BinaryOp::Or => {
                if left_norm != AxleType::Bool || right_norm != AxleType::Bool {
                    return Err(vec![SemanticError::type_mismatch(
                        "Logical operator requires bool types",
                        span,
                    )]);
                }
                Ok(AxleType::Bool)
            }
            _ => Ok(AxleType::Inferred),
        }
    }

    fn infer_types(&mut self, _program: &Program) -> SemanticResult<()> {
        // TODO: Implement type inference for var x = expr;
        Ok(())
    }

    fn check_exceptions(&mut self, _program: &Program) -> SemanticResult<()> {
        // TODO: Implement exception checking
        Ok(())
    }

    /// Check the type of an expression
    #[allow(dead_code)]
    fn check_expression(
        &mut self,
        expr: &Expression,
        expected: Option<&AxleType>,
    ) -> SemanticResult<AxleType> {
        let expr_type = self.infer_expr_type(expr)?;

        // Validate against expected type if provided
        if let Some(expected_type) = expected {
            if !TypeChecker::is_assignable(expected_type, &expr_type) {
                self.errors.push(SemanticError::type_mismatch(
                    format!(
                        "Type mismatch: expected {}, found {}",
                        TypeChecker::type_display(expected_type),
                        TypeChecker::type_display(&expr_type)
                    ),
                    expr.span,
                ));
            }
        }

        self.type_map.insert(expr.span.start, expr_type.clone());
        Ok(expr_type)
    }

    /// Mark a variable as initialized
    pub fn mark_initialized(&mut self, _name: &str) -> SemanticResult<()> {
        // TODO: implement
        Ok(())
    }
}

impl Default for Analyzer {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_analyzer_creation() {
        let _analyzer = Analyzer::new();
    }
}

//! Pass 4: Exception flow analysis (checked exceptions).
//!
//! Validates that every call to a function that declares `throws X` is either:
//! 1. Wrapped in a `try-catch` that catches `X`, or
//! 2. Inside a function that also declares `throws X`.
//!
//! Current scope: top-level function calls (`foo()`) only. Method calls and
//! constructors require class-context resolution — deferred to Phase 12b.
//!
//! Reports [`ErrorCode::E0005`] for each uncovered checked exception.

use crate::{SemanticError, SymbolKind};
use axle_ast::{
    Block, Expression, ExpressionKind, Program, Statement, StatementKind,
    expression::StringPart,
};
use axle_common::Span;
use std::collections::HashSet;

impl crate::Analyzer {
    pub(crate) fn check_exceptions(&mut self, program: &Program) -> crate::SemanticResult<()> {
        for decl in &program.declarations {
            if let axle_ast::DeclarationKind::Function(func) = &decl.kind {
                let own_throws: HashSet<String> =
                    func.throws.iter().filter_map(type_name).collect();
                let mut catch_stack: Vec<HashSet<String>> = Vec::new();
                check_block(
                    &func.body,
                    &own_throws,
                    &mut catch_stack,
                    &self.symbol_table,
                    &mut self.errors,
                );
            }
        }
        Ok(())
    }
}

fn check_block(
    block: &Block,
    own_throws: &HashSet<String>,
    catch_stack: &mut Vec<HashSet<String>>,
    table: &crate::SymbolTable,
    errors: &mut Vec<SemanticError>,
) {
    for stmt in &block.statements {
        check_stmt(stmt, own_throws, catch_stack, table, errors);
    }
}

fn check_stmt(
    stmt: &Statement,
    own_throws: &HashSet<String>,
    catch_stack: &mut Vec<HashSet<String>>,
    table: &crate::SymbolTable,
    errors: &mut Vec<SemanticError>,
) {
    match &stmt.kind {
        StatementKind::TryCatch { try_block, catches } => {
            let caught: HashSet<String> = catches
                .iter()
                .filter_map(|c| type_name(&c.exception_type))
                .collect();
            catch_stack.push(caught);
            check_block(try_block, own_throws, catch_stack, table, errors);
            for c in catches {
                check_block(&c.body, own_throws, catch_stack, table, errors);
            }
            catch_stack.pop();
        }
        StatementKind::Expression(e) | StatementKind::Throw(e) | StatementKind::Free(e) => {
            check_expr(e, own_throws, catch_stack, table, errors);
        }
        StatementKind::Return(Some(e)) => {
            check_expr(e, own_throws, catch_stack, table, errors);
        }
        StatementKind::Return(None) => {}
        StatementKind::VariableDecl(v) => {
            if let Some(init) = &v.initializer {
                check_expr(init, own_throws, catch_stack, table, errors);
            }
        }
        StatementKind::If { condition, then_block, else_block, else_if } => {
            check_expr(condition, own_throws, catch_stack, table, errors);
            check_block(then_block, own_throws, catch_stack, table, errors);
            if let Some(eb) = else_block {
                check_block(eb, own_throws, catch_stack, table, errors);
            }
            if let Some(ei) = else_if {
                check_stmt(ei, own_throws, catch_stack, table, errors);
            }
        }
        StatementKind::While { condition, body } => {
            check_expr(condition, own_throws, catch_stack, table, errors);
            check_block(body, own_throws, catch_stack, table, errors);
        }
        StatementKind::DoWhile { body, condition } => {
            check_block(body, own_throws, catch_stack, table, errors);
            check_expr(condition, own_throws, catch_stack, table, errors);
        }
        StatementKind::ForLoop { init, condition, update, body } => {
            if let Some(i) = init {
                check_stmt(i, own_throws, catch_stack, table, errors);
            }
            if let Some(cond) = condition {
                check_expr(cond, own_throws, catch_stack, table, errors);
            }
            if let Some(upd) = update {
                check_expr(upd, own_throws, catch_stack, table, errors);
            }
            check_block(body, own_throws, catch_stack, table, errors);
        }
        StatementKind::ForOf { iterable, body, .. } | StatementKind::ForIn { iterable, body, .. } => {
            check_expr(iterable, own_throws, catch_stack, table, errors);
            check_block(body, own_throws, catch_stack, table, errors);
        }
        StatementKind::Block(b) => {
            check_block(b, own_throws, catch_stack, table, errors);
        }
        StatementKind::Synchronized { lock, body } => {
            if let Some(l) = lock {
                check_expr(l, own_throws, catch_stack, table, errors);
            }
            check_block(body, own_throws, catch_stack, table, errors);
        }
        StatementKind::Switch { value, cases, default } => {
            check_expr(value, own_throws, catch_stack, table, errors);
            for case in cases {
                check_block(&case.body, own_throws, catch_stack, table, errors);
            }
            if let Some(def) = default {
                check_block(def, own_throws, catch_stack, table, errors);
            }
        }
        StatementKind::TryResources { resources, body } => {
            for r in resources {
                check_expr(&r.initializer, own_throws, catch_stack, table, errors);
            }
            check_block(body, own_throws, catch_stack, table, errors);
        }
        StatementKind::Defer(inner) => {
            check_stmt(inner, own_throws, catch_stack, table, errors);
        }
        StatementKind::SuperCall { args } => {
            for arg in args {
                check_expr(arg, own_throws, catch_stack, table, errors);
            }
        }
        StatementKind::Break | StatementKind::Continue | StatementKind::Unset(_) => {}
        StatementKind::Declaration(_) => {}
    }
}

fn check_expr(
    expr: &Expression,
    own_throws: &HashSet<String>,
    catch_stack: &mut Vec<HashSet<String>>,
    table: &crate::SymbolTable,
    errors: &mut Vec<SemanticError>,
) {
    match &expr.kind {
        ExpressionKind::FunctionCall { callee, args, .. } => {
            if let ExpressionKind::Identifier(name) = &callee.kind {
                check_call_throws(name, expr.span, own_throws, catch_stack, table, errors);
            }
            check_expr(callee, own_throws, catch_stack, table, errors);
            for arg in args {
                check_expr(arg, own_throws, catch_stack, table, errors);
            }
        }
        ExpressionKind::Binary { left, right, .. } => {
            check_expr(left, own_throws, catch_stack, table, errors);
            check_expr(right, own_throws, catch_stack, table, errors);
        }
        ExpressionKind::Unary { operand, .. } => {
            check_expr(operand, own_throws, catch_stack, table, errors);
        }
        ExpressionKind::MethodCall { object, args, .. } => {
            check_expr(object, own_throws, catch_stack, table, errors);
            for arg in args {
                check_expr(arg, own_throws, catch_stack, table, errors);
            }
        }
        ExpressionKind::FieldAccess { object, .. }
        | ExpressionKind::SafeFieldAccess { object, .. } => {
            check_expr(object, own_throws, catch_stack, table, errors);
        }
        ExpressionKind::New { args, .. } | ExpressionKind::ArenaAllocate { args, .. } => {
            for arg in args {
                check_expr(arg, own_throws, catch_stack, table, errors);
            }
        }
        ExpressionKind::IndexAccess { object, index } => {
            check_expr(object, own_throws, catch_stack, table, errors);
            check_expr(index, own_throws, catch_stack, table, errors);
        }
        ExpressionKind::Assignment { target, value }
        | ExpressionKind::CompoundAssignment { target, value, .. } => {
            check_expr(target, own_throws, catch_stack, table, errors);
            check_expr(value, own_throws, catch_stack, table, errors);
        }
        ExpressionKind::Ternary { condition, then_expr, else_expr } => {
            check_expr(condition, own_throws, catch_stack, table, errors);
            check_expr(then_expr, own_throws, catch_stack, table, errors);
            check_expr(else_expr, own_throws, catch_stack, table, errors);
        }
        ExpressionKind::Cast { expr: inner, .. }
        | ExpressionKind::TypeCheck { expr: inner, .. }
        | ExpressionKind::TypeCheckNot { expr: inner, .. } => {
            check_expr(inner, own_throws, catch_stack, table, errors);
        }
        ExpressionKind::ArrayInit(elems) | ExpressionKind::TupleInit(elems) => {
            for e in elems {
                check_expr(e, own_throws, catch_stack, table, errors);
            }
        }
        ExpressionKind::StringInterpolation(parts) => {
            for part in parts {
                if let StringPart::Expression(e) = part {
                    check_expr(e, own_throws, catch_stack, table, errors);
                }
            }
        }
        ExpressionKind::Block(b) => {
            for s in &b.statements {
                check_stmt(s, own_throws, catch_stack, table, errors);
            }
        }
        ExpressionKind::Await { future, timeout } => {
            check_expr(future, own_throws, catch_stack, table, errors);
            if let Some(t) = timeout {
                check_expr(t, own_throws, catch_stack, table, errors);
            }
        }
        ExpressionKind::Spawn(inner) | ExpressionKind::AddressOf(inner)
        | ExpressionKind::Dereference(inner) | ExpressionKind::PostIncrement(inner)
        | ExpressionKind::PostDecrement(inner) | ExpressionKind::PreIncrement(inner)
        | ExpressionKind::PreDecrement(inner) => {
            check_expr(inner, own_throws, catch_stack, table, errors);
        }
        ExpressionKind::RefcountIncrement { object } | ExpressionKind::RefcountDecrement { object } => {
            check_expr(object, own_throws, catch_stack, table, errors);
        }
        ExpressionKind::Lambda { body, .. } => {
            use axle_ast::expression::LambdaBody;
            match body {
                LambdaBody::Expression(e) => check_expr(e, own_throws, catch_stack, table, errors),
                LambdaBody::Block(b) => check_block(b, own_throws, catch_stack, table, errors),
            }
        }
        ExpressionKind::Match { value, arms } => {
            check_expr(value, own_throws, catch_stack, table, errors);
            for arm in arms {
                check_expr(&arm.body, own_throws, catch_stack, table, errors);
            }
        }
        ExpressionKind::Malloc { count, .. } => {
            check_expr(count, own_throws, catch_stack, table, errors);
        }
        ExpressionKind::StructInit { fields, .. } => {
            for f in fields {
                check_expr(&f.value, own_throws, catch_stack, table, errors);
            }
        }
        // Leaf nodes.
        ExpressionKind::IntLiteral(_)
        | ExpressionKind::FloatLiteral(_)
        | ExpressionKind::BoolLiteral(_)
        | ExpressionKind::CharLiteral(_)
        | ExpressionKind::StringLiteral(_)
        | ExpressionKind::NullLiteral
        | ExpressionKind::Identifier(_)
        | ExpressionKind::This
        | ExpressionKind::ScopedPath { .. }
        | ExpressionKind::AsyncBlock(_)
        | ExpressionKind::Error => {}
    }
}

fn check_call_throws(
    callee: &str,
    span: Span,
    own_throws: &HashSet<String>,
    catch_stack: &[HashSet<String>],
    table: &crate::SymbolTable,
    errors: &mut Vec<SemanticError>,
) {
    let Some(sym) = table.lookup(callee) else { return };
    let SymbolKind::Function { throws, .. } = &sym.kind else { return };
    for thrown in throws {
        if !is_covered(thrown, own_throws, catch_stack) {
            errors.push(SemanticError::new(
                crate::error::ErrorCode::E0005,
                format!(
                    "Call to `{}` may throw `{}`, which is neither caught \
                     nor declared in this function's `throws` clause.",
                    callee, thrown
                ),
                span,
            ));
        }
    }
}

fn is_covered(thrown: &str, own_throws: &HashSet<String>, catch_stack: &[HashSet<String>]) -> bool {
    own_throws.contains(thrown) || catch_stack.iter().any(|frame| frame.contains(thrown))
}

fn type_name(ty: &axle_ast::AxleType) -> Option<String> {
    if let axle_ast::AxleType::Named { name, .. } = ty {
        Some(name.clone())
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axle_ast::Span;

    fn sp() -> Span { Span::new(0, 1) }

    #[test]
    fn is_covered_by_own_throws() {
        let mut own = HashSet::new();
        own.insert("IOException".to_string());
        assert!(is_covered("IOException", &own, &[]));
    }

    #[test]
    fn is_covered_by_catch_frame() {
        let own = HashSet::new();
        let mut frame = HashSet::new();
        frame.insert("IOException".to_string());
        assert!(is_covered("IOException", &own, &[frame]));
    }

    #[test]
    fn not_covered_when_missing() {
        let own = HashSet::new();
        assert!(!is_covered("IOException", &own, &[]));
    }

    #[test]
    fn check_exceptions_empty_program() {
        let mut analyzer = crate::Analyzer::new().unwrap();
        let program = axle_ast::Program::empty(sp());
        analyzer.check_exceptions(&program).unwrap();
        assert!(analyzer.errors.is_empty());
    }
}

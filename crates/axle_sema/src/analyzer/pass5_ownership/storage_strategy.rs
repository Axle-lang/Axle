//! Storage strategy selection for heap-creating expressions.
//!
//! Walks each function body, visits every `Expression::New` (and later
//! `Malloc`, `ArenaAllocate`), and records a [`Storage`] decision in the
//! [`OwnershipMap`](crate::ir::OwnershipMap) keyed by the expression's
//! `NodeId`.
//!
//! The full audit pipeline (§8.5) chains:
//!
//!   1. escape_analysis   — does the allocation leave the scope?
//!   2. storage_strategy  — map escape_kind + annotations → Stack/Arena/Heap
//!   3. rewrite_allocations — mutate `New` → `ArenaAllocate` where applicable
//!
//! For now this MVP assigns `Storage::Heap` to every allocation site —
//! the conservative-but-correct choice that preserves today's behaviour
//! while giving codegen a single NodeId-keyed source of truth instead of
//! ad-hoc lookups. Smarter policy lands in follow-ups.

use crate::ir::Storage;
use axle_ast::{Block, DeclarationKind, Expression, ExpressionKind, Program, Statement, StatementKind};

impl crate::Analyzer {
    /// Pass 5 storage assignment — populates OwnershipMap.storage for every
    /// heap-creating expression in the program.
    pub(crate) fn assign_storage_strategy(&mut self, program: &Program) {
        for decl in &program.declarations {
            if let DeclarationKind::Function(func) = &decl.kind {
                visit_block(&func.body, &mut self.ownership_map);
            }
        }
    }
}

fn visit_block(block: &Block, map: &mut crate::ir::OwnershipMap) {
    for stmt in &block.statements {
        visit_stmt(stmt, map);
    }
}

fn visit_stmt(stmt: &Statement, map: &mut crate::ir::OwnershipMap) {
    match &stmt.kind {
        StatementKind::VariableDecl(v) => {
            if let Some(init) = &v.initializer {
                visit_expr(init, map);
            }
        }
        StatementKind::Expression(e) | StatementKind::Throw(e) | StatementKind::Free(e) => {
            visit_expr(e, map);
        }
        StatementKind::Return(Some(e)) => visit_expr(e, map),
        StatementKind::If { condition, then_block, else_block, else_if } => {
            visit_expr(condition, map);
            visit_block(then_block, map);
            if let Some(b) = else_block {
                visit_block(b, map);
            }
            if let Some(ei) = else_if {
                visit_stmt(ei, map);
            }
        }
        StatementKind::While { condition, body } => {
            visit_expr(condition, map);
            visit_block(body, map);
        }
        StatementKind::DoWhile { body, condition } => {
            visit_block(body, map);
            visit_expr(condition, map);
        }
        StatementKind::ForLoop { init, condition, update, body } => {
            if let Some(s) = init {
                visit_stmt(s, map);
            }
            if let Some(c) = condition {
                visit_expr(c, map);
            }
            if let Some(u) = update {
                visit_expr(u, map);
            }
            visit_block(body, map);
        }
        StatementKind::ForOf { iterable, body, .. }
        | StatementKind::ForIn { iterable, body, .. } => {
            visit_expr(iterable, map);
            visit_block(body, map);
        }
        StatementKind::Block(b) => visit_block(b, map),
        StatementKind::Switch { value, cases, default } => {
            visit_expr(value, map);
            for case in cases {
                visit_block(&case.body, map);
            }
            if let Some(d) = default {
                visit_block(d, map);
            }
        }
        StatementKind::Defer(inner) => visit_stmt(inner, map),
        StatementKind::SuperCall { args } => {
            for a in args {
                visit_expr(a, map);
            }
        }
        _ => {}
    }
}

fn visit_expr(expr: &Expression, map: &mut crate::ir::OwnershipMap) {
    match &expr.kind {
        ExpressionKind::New { args, .. } => {
            // MVP policy: every `new` allocates on the heap.
            // Future escape analysis will switch scope-local allocations
            // to Arena or Stack.
            map.set_storage(expr.id, Storage::Heap);
            for a in args {
                visit_expr(a, map);
            }
        }
        ExpressionKind::Malloc { count, .. } => {
            map.set_storage(expr.id, Storage::Heap);
            visit_expr(count, map);
        }
        ExpressionKind::Binary { left, right, .. } => {
            visit_expr(left, map);
            visit_expr(right, map);
        }
        ExpressionKind::Unary { operand, .. } => visit_expr(operand, map),
        ExpressionKind::Ternary { condition, then_expr, else_expr } => {
            visit_expr(condition, map);
            visit_expr(then_expr, map);
            visit_expr(else_expr, map);
        }
        ExpressionKind::FunctionCall { callee, args, .. } => {
            visit_expr(callee, map);
            for a in args {
                visit_expr(a, map);
            }
        }
        ExpressionKind::MethodCall { object, args, .. } => {
            visit_expr(object, map);
            for a in args {
                visit_expr(a, map);
            }
        }
        ExpressionKind::Assignment { target, value } => {
            visit_expr(target, map);
            visit_expr(value, map);
        }
        ExpressionKind::FieldAccess { object, .. }
        | ExpressionKind::SafeFieldAccess { object, .. } => visit_expr(object, map),
        ExpressionKind::IndexAccess { object, index } => {
            visit_expr(object, map);
            visit_expr(index, map);
        }
        ExpressionKind::Cast { expr: inner, .. }
        | ExpressionKind::TypeCheck { expr: inner, .. }
        | ExpressionKind::TypeCheckNot { expr: inner, .. } => visit_expr(inner, map),
        ExpressionKind::ArrayInit(elems) => {
            for e in elems {
                visit_expr(e, map);
            }
        }
        ExpressionKind::Match { value, arms } => {
            visit_expr(value, map);
            for arm in arms {
                visit_expr(&arm.body, map);
            }
        }
        _ => {}
    }
}

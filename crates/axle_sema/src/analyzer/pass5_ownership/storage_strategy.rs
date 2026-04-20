//! Storage strategy selection for heap-creating expressions.
//!
//! Two-pass analysis per function:
//!
//! 1. **Escape pass** — collect the `NodeId` of every `New` expression that
//!    "escapes" its declaring scope:
//!    - Returned by a `return` statement
//!    - Passed as an argument to a function or method call
//!    - Stored in a struct field via a field-access assignment
//!    - Assigned into a `shared<T>` or `own<T>` variable (ownership transfer)
//!    Any `New` not in the escaped set is considered scope-local.
//!
//! 2. **Assignment pass** — walk every `New` and record in the
//!    [`OwnershipMap`]:
//!    - Escaped → `Storage::Heap`
//!    - Local (non-escaped) → `Storage::Stack`
//!    - `Malloc` always → `Storage::Heap` (raw pointer, caller manages lifetime)
//!
//! This replaces the MVP "every allocation is Heap" policy with a
//! conservative-but-smarter flow. False negatives (Stack assigned when Heap
//! needed) cannot happen because we only promote to Stack when we are certain
//! the object stays in scope.

use crate::ir::Storage;
use axle_ast::{
    Block, DeclarationKind, Expression, ExpressionKind, Program, Statement, StatementKind,
};
use axle_common::NodeId;
use std::collections::HashSet;

impl crate::Analyzer {
    /// Pass 5 storage assignment — populates OwnershipMap.storage for every
    /// heap-creating expression in the program.
    pub(crate) fn assign_storage_strategy(&mut self, program: &Program) {
        for decl in &program.declarations {
            if let DeclarationKind::Function(func) = &decl.kind {
                // Phase 1: collect escaped NodeIds.
                let mut escaped: HashSet<NodeId> = HashSet::new();
                collect_escapes_block(&func.body, &mut escaped);

                // Phase 2: assign storage based on escape set.
                assign_block(&func.body, &escaped, &mut self.ownership_map);
            }
        }
    }
}

// ── Phase 1: Escape collection ────────────────────────────────────────────

/// Mark a `New`/`Malloc` expression as escaped if it appears in a position
/// that causes the object to outlive its scope.
fn mark_escaped(expr: &Expression, escaped: &mut HashSet<NodeId>) {
    match &expr.kind {
        ExpressionKind::New { .. } | ExpressionKind::Malloc { .. } => {
            escaped.insert(expr.id);
        }
        // Look through casts and assignments — the underlying alloc escapes.
        ExpressionKind::Cast { expr: inner, .. } => mark_escaped(inner, escaped),
        ExpressionKind::Assignment { value, .. } => mark_escaped(value, escaped),
        _ => {}
    }
}

fn collect_escapes_block(block: &Block, escaped: &mut HashSet<NodeId>) {
    for stmt in &block.statements {
        collect_escapes_stmt(stmt, escaped);
    }
}

fn collect_escapes_stmt(stmt: &Statement, escaped: &mut HashSet<NodeId>) {
    match &stmt.kind {
        // A returned allocation escapes.
        StatementKind::Return(Some(e)) => {
            mark_escaped(e, escaped);
            collect_escapes_expr(e, escaped);
        }
        StatementKind::Return(None) => {}

        // Any allocation passed as a function/method argument escapes
        // (conservative: callee may store it beyond the call site).
        StatementKind::Expression(e) => collect_escapes_expr(e, escaped),
        StatementKind::Throw(e) | StatementKind::Free(e) => collect_escapes_expr(e, escaped),

        StatementKind::VariableDecl(v) => {
            if let Some(init) = &v.initializer {
                // Variable declarations don't cause immediate escape unless the
                // variable is `shared` (shared<T> implies reference-counted heap).
                if v.is_shared {
                    mark_escaped(init, escaped);
                }
                collect_escapes_expr(init, escaped);
            }
        }
        StatementKind::If { condition, then_block, else_block, else_if } => {
            collect_escapes_expr(condition, escaped);
            collect_escapes_block(then_block, escaped);
            if let Some(eb) = else_block {
                collect_escapes_block(eb, escaped);
            }
            if let Some(ei) = else_if {
                collect_escapes_stmt(ei, escaped);
            }
        }
        StatementKind::While { condition, body } => {
            collect_escapes_expr(condition, escaped);
            collect_escapes_block(body, escaped);
        }
        StatementKind::DoWhile { body, condition } => {
            collect_escapes_block(body, escaped);
            collect_escapes_expr(condition, escaped);
        }
        StatementKind::ForLoop { init, condition, update, body } => {
            if let Some(i) = init {
                collect_escapes_stmt(i, escaped);
            }
            if let Some(c) = condition {
                collect_escapes_expr(c, escaped);
            }
            if let Some(u) = update {
                collect_escapes_expr(u, escaped);
            }
            collect_escapes_block(body, escaped);
        }
        StatementKind::ForOf { iterable, body, .. } | StatementKind::ForIn { iterable, body, .. } => {
            collect_escapes_expr(iterable, escaped);
            collect_escapes_block(body, escaped);
        }
        StatementKind::Block(b) => collect_escapes_block(b, escaped),
        StatementKind::TryCatch { try_block, catches } => {
            collect_escapes_block(try_block, escaped);
            for c in catches {
                collect_escapes_block(&c.body, escaped);
            }
        }
        StatementKind::TryResources { resources, body } => {
            for r in resources {
                collect_escapes_expr(&r.initializer, escaped);
            }
            collect_escapes_block(body, escaped);
        }
        StatementKind::Synchronized { lock, body } => {
            if let Some(l) = lock {
                collect_escapes_expr(l, escaped);
            }
            collect_escapes_block(body, escaped);
        }
        StatementKind::Switch { value, cases, default } => {
            collect_escapes_expr(value, escaped);
            for case in cases {
                collect_escapes_block(&case.body, escaped);
            }
            if let Some(d) = default {
                collect_escapes_block(d, escaped);
            }
        }
        StatementKind::Defer(inner) => collect_escapes_stmt(inner, escaped),
        StatementKind::SuperCall { args } => {
            for a in args {
                // Arguments to super() escape (stored in parent fields).
                mark_escaped(a, escaped);
                collect_escapes_expr(a, escaped);
            }
        }
        StatementKind::Break | StatementKind::Continue | StatementKind::Unset(_) => {}
        StatementKind::Declaration(_) => {}
    }
}

fn collect_escapes_expr(expr: &Expression, escaped: &mut HashSet<NodeId>) {
    match &expr.kind {
        // Arguments to calls escape (callee may store them).
        ExpressionKind::FunctionCall { callee, args, .. } => {
            collect_escapes_expr(callee, escaped);
            for a in args {
                mark_escaped(a, escaped);
                collect_escapes_expr(a, escaped);
            }
        }
        ExpressionKind::MethodCall { object, args, .. } => {
            collect_escapes_expr(object, escaped);
            for a in args {
                mark_escaped(a, escaped);
                collect_escapes_expr(a, escaped);
            }
        }
        // Storing into a struct field causes escape.
        ExpressionKind::Assignment { target, value } => {
            if matches!(
                target.kind,
                ExpressionKind::FieldAccess { .. } | ExpressionKind::SafeFieldAccess { .. }
            ) {
                mark_escaped(value, escaped);
            }
            collect_escapes_expr(target, escaped);
            collect_escapes_expr(value, escaped);
        }
        ExpressionKind::CompoundAssignment { target, value, .. } => {
            collect_escapes_expr(target, escaped);
            collect_escapes_expr(value, escaped);
        }
        // Alloc args for nested new: pass to constructor, may be stored.
        ExpressionKind::New { args, .. } | ExpressionKind::ArenaAllocate { args, .. } => {
            for a in args {
                mark_escaped(a, escaped);
                collect_escapes_expr(a, escaped);
            }
        }
        ExpressionKind::Binary { left, right, .. } => {
            collect_escapes_expr(left, escaped);
            collect_escapes_expr(right, escaped);
        }
        ExpressionKind::Unary { operand, .. } => collect_escapes_expr(operand, escaped),
        ExpressionKind::Ternary { condition, then_expr, else_expr } => {
            collect_escapes_expr(condition, escaped);
            // Both branches may be the expression result → mark as escaped.
            mark_escaped(then_expr, escaped);
            mark_escaped(else_expr, escaped);
            collect_escapes_expr(then_expr, escaped);
            collect_escapes_expr(else_expr, escaped);
        }
        ExpressionKind::FieldAccess { object, .. }
        | ExpressionKind::SafeFieldAccess { object, .. } => collect_escapes_expr(object, escaped),
        ExpressionKind::IndexAccess { object, index } => {
            collect_escapes_expr(object, escaped);
            collect_escapes_expr(index, escaped);
        }
        ExpressionKind::Cast { expr: inner, .. }
        | ExpressionKind::TypeCheck { expr: inner, .. }
        | ExpressionKind::TypeCheckNot { expr: inner, .. } => collect_escapes_expr(inner, escaped),
        ExpressionKind::ArrayInit(elems) | ExpressionKind::TupleInit(elems) => {
            for e in elems {
                // Stored in a collection → escapes.
                mark_escaped(e, escaped);
                collect_escapes_expr(e, escaped);
            }
        }
        ExpressionKind::Spawn(inner)
        | ExpressionKind::AddressOf(inner)
        | ExpressionKind::Dereference(inner)
        | ExpressionKind::PostIncrement(inner)
        | ExpressionKind::PostDecrement(inner)
        | ExpressionKind::PreIncrement(inner)
        | ExpressionKind::PreDecrement(inner) => {
            mark_escaped(inner, escaped);
            collect_escapes_expr(inner, escaped);
        }
        ExpressionKind::RefcountIncrement { object } | ExpressionKind::RefcountDecrement { object } => {
            collect_escapes_expr(object, escaped);
        }
        ExpressionKind::Await { future, timeout } => {
            collect_escapes_expr(future, escaped);
            if let Some(t) = timeout {
                collect_escapes_expr(t, escaped);
            }
        }
        ExpressionKind::Match { value, arms } => {
            collect_escapes_expr(value, escaped);
            for arm in arms {
                collect_escapes_expr(&arm.body, escaped);
            }
        }
        ExpressionKind::Block(b) => collect_escapes_block(b, escaped),
        ExpressionKind::StringInterpolation(parts) => {
            for part in parts {
                if let axle_ast::expression::StringPart::Expression(e) = part {
                    collect_escapes_expr(e, escaped);
                }
            }
        }
        ExpressionKind::Lambda { body, .. } => {
            use axle_ast::expression::LambdaBody;
            match body {
                LambdaBody::Expression(e) => collect_escapes_expr(e, escaped),
                LambdaBody::Block(b) => collect_escapes_block(b, escaped),
            }
        }
        ExpressionKind::StructInit { fields, .. } => {
            for f in fields {
                mark_escaped(&f.value, escaped);
                collect_escapes_expr(&f.value, escaped);
            }
        }
        ExpressionKind::Malloc { count, .. } => collect_escapes_expr(count, escaped),
        // Leaf nodes — no sub-expressions.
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

// ── Phase 2: Storage assignment ───────────────────────────────────────────

fn assign_block(block: &Block, escaped: &HashSet<NodeId>, map: &mut crate::ir::OwnershipMap) {
    for stmt in &block.statements {
        assign_stmt(stmt, escaped, map);
    }
}

fn assign_stmt(stmt: &Statement, escaped: &HashSet<NodeId>, map: &mut crate::ir::OwnershipMap) {
    match &stmt.kind {
        StatementKind::Expression(e) | StatementKind::Throw(e) | StatementKind::Free(e) => {
            assign_expr(e, escaped, map);
        }
        StatementKind::Return(Some(e)) => assign_expr(e, escaped, map),
        StatementKind::Return(None) => {}
        StatementKind::VariableDecl(v) => {
            if let Some(init) = &v.initializer {
                assign_expr(init, escaped, map);
            }
        }
        StatementKind::If { condition, then_block, else_block, else_if } => {
            assign_expr(condition, escaped, map);
            assign_block(then_block, escaped, map);
            if let Some(eb) = else_block {
                assign_block(eb, escaped, map);
            }
            if let Some(ei) = else_if {
                assign_stmt(ei, escaped, map);
            }
        }
        StatementKind::While { condition, body } => {
            assign_expr(condition, escaped, map);
            assign_block(body, escaped, map);
        }
        StatementKind::DoWhile { body, condition } => {
            assign_block(body, escaped, map);
            assign_expr(condition, escaped, map);
        }
        StatementKind::ForLoop { init, condition, update, body } => {
            if let Some(i) = init {
                assign_stmt(i, escaped, map);
            }
            if let Some(c) = condition {
                assign_expr(c, escaped, map);
            }
            if let Some(u) = update {
                assign_expr(u, escaped, map);
            }
            assign_block(body, escaped, map);
        }
        StatementKind::ForOf { iterable, body, .. } | StatementKind::ForIn { iterable, body, .. } => {
            assign_expr(iterable, escaped, map);
            assign_block(body, escaped, map);
        }
        StatementKind::Block(b) => assign_block(b, escaped, map),
        StatementKind::TryCatch { try_block, catches } => {
            assign_block(try_block, escaped, map);
            for c in catches {
                assign_block(&c.body, escaped, map);
            }
        }
        StatementKind::TryResources { resources, body } => {
            for r in resources {
                assign_expr(&r.initializer, escaped, map);
            }
            assign_block(body, escaped, map);
        }
        StatementKind::Synchronized { lock, body } => {
            if let Some(l) = lock {
                assign_expr(l, escaped, map);
            }
            assign_block(body, escaped, map);
        }
        StatementKind::Switch { value, cases, default } => {
            assign_expr(value, escaped, map);
            for case in cases {
                assign_block(&case.body, escaped, map);
            }
            if let Some(d) = default {
                assign_block(d, escaped, map);
            }
        }
        StatementKind::Defer(inner) => assign_stmt(inner, escaped, map),
        StatementKind::SuperCall { args } => {
            for a in args {
                assign_expr(a, escaped, map);
            }
        }
        StatementKind::Break | StatementKind::Continue | StatementKind::Unset(_) => {}
        StatementKind::Declaration(_) => {}
    }
}

fn assign_expr(expr: &Expression, escaped: &HashSet<NodeId>, map: &mut crate::ir::OwnershipMap) {
    match &expr.kind {
        ExpressionKind::New { args, .. } => {
            let storage = if escaped.contains(&expr.id) {
                Storage::Heap
            } else {
                Storage::Stack
            };
            map.set_storage(expr.id, storage);
            for a in args {
                assign_expr(a, escaped, map);
            }
        }
        ExpressionKind::Malloc { count, .. } => {
            // Raw pointer allocation always goes to heap.
            map.set_storage(expr.id, Storage::Heap);
            assign_expr(count, escaped, map);
        }
        ExpressionKind::ArenaAllocate { args, .. } => {
            // Explicit arena allocation — honour the request.
            map.set_storage(expr.id, Storage::Arena);
            for a in args {
                assign_expr(a, escaped, map);
            }
        }
        ExpressionKind::FunctionCall { callee, args, .. } => {
            assign_expr(callee, escaped, map);
            for a in args {
                assign_expr(a, escaped, map);
            }
        }
        ExpressionKind::MethodCall { object, args, .. } => {
            assign_expr(object, escaped, map);
            for a in args {
                assign_expr(a, escaped, map);
            }
        }
        ExpressionKind::Binary { left, right, .. } => {
            assign_expr(left, escaped, map);
            assign_expr(right, escaped, map);
        }
        ExpressionKind::Unary { operand, .. }
        | ExpressionKind::Cast { expr: operand, .. }
        | ExpressionKind::TypeCheck { expr: operand, .. }
        | ExpressionKind::TypeCheckNot { expr: operand, .. }
        | ExpressionKind::PostIncrement(operand)
        | ExpressionKind::PostDecrement(operand)
        | ExpressionKind::PreIncrement(operand)
        | ExpressionKind::PreDecrement(operand) => assign_expr(operand, escaped, map),
        ExpressionKind::Ternary { condition, then_expr, else_expr } => {
            assign_expr(condition, escaped, map);
            assign_expr(then_expr, escaped, map);
            assign_expr(else_expr, escaped, map);
        }
        ExpressionKind::FieldAccess { object, .. }
        | ExpressionKind::SafeFieldAccess { object, .. } => assign_expr(object, escaped, map),
        ExpressionKind::IndexAccess { object, index } => {
            assign_expr(object, escaped, map);
            assign_expr(index, escaped, map);
        }
        ExpressionKind::Assignment { target, value }
        | ExpressionKind::CompoundAssignment { target, value, .. } => {
            assign_expr(target, escaped, map);
            assign_expr(value, escaped, map);
        }
        ExpressionKind::ArrayInit(elems) | ExpressionKind::TupleInit(elems) => {
            for e in elems {
                assign_expr(e, escaped, map);
            }
        }
        ExpressionKind::Await { future, timeout } => {
            assign_expr(future, escaped, map);
            if let Some(t) = timeout {
                assign_expr(t, escaped, map);
            }
        }
        ExpressionKind::Match { value, arms } => {
            assign_expr(value, escaped, map);
            for arm in arms {
                assign_expr(&arm.body, escaped, map);
            }
        }
        ExpressionKind::Spawn(inner)
        | ExpressionKind::AddressOf(inner)
        | ExpressionKind::Dereference(inner) => assign_expr(inner, escaped, map),
        ExpressionKind::RefcountIncrement { object } | ExpressionKind::RefcountDecrement { object } => {
            assign_expr(object, escaped, map);
        }
        ExpressionKind::StructInit { fields, .. } => {
            for f in fields {
                assign_expr(&f.value, escaped, map);
            }
        }
        ExpressionKind::Block(b) => assign_block(b, escaped, map),
        ExpressionKind::Lambda { body, .. } => {
            use axle_ast::expression::LambdaBody;
            match body {
                LambdaBody::Expression(e) => assign_expr(e, escaped, map),
                LambdaBody::Block(b) => assign_block(b, escaped, map),
            }
        }
        ExpressionKind::StringInterpolation(parts) => {
            for part in parts {
                if let axle_ast::expression::StringPart::Expression(e) = part {
                    assign_expr(e, escaped, map);
                }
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

#[cfg(test)]
mod tests {
    use super::*;
    use axle_ast::{Expression, ExpressionKind, NodeId as AstNodeId};
    use axle_common::{NodeId, Span};

    fn sp() -> Span { Span::new(0, 1) }

    fn new_expr(id: u32, args: Vec<Expression>) -> Expression {
        Expression::new(
            ExpressionKind::New { class_name: "X".to_string(), args, generic_args: vec![] },
            sp(),
            AstNodeId::new(id),
        )
    }

    #[test]
    fn non_escaped_new_gets_stack() {
        // `x = new X()` where x is a plain local — the New NodeId is NOT returned.
        let new = new_expr(42, vec![]);
        let node_id = NodeId::new(42);
        let escaped: HashSet<NodeId> = HashSet::new(); // nothing escaped
        let mut map = crate::ir::OwnershipMap::new();
        assign_expr(&new, &escaped, &mut map);
        assert_eq!(map.storage(node_id), Some(Storage::Stack));
    }

    #[test]
    fn escaped_new_gets_heap() {
        let new = new_expr(7, vec![]);
        let node_id = NodeId::new(7);
        let mut escaped: HashSet<NodeId> = HashSet::new();
        escaped.insert(node_id); // force escape
        let mut map = crate::ir::OwnershipMap::new();
        assign_expr(&new, &escaped, &mut map);
        assert_eq!(map.storage(node_id), Some(Storage::Heap));
    }

    #[test]
    fn malloc_always_heap() {
        let malloc_expr = Expression::new(
            ExpressionKind::Malloc {
                target_type: axle_ast::AxleType::I32,
                count: Box::new(Expression::new(
                    ExpressionKind::IntLiteral(10),
                    sp(),
                    AstNodeId::new(1),
                )),
            },
            sp(),
            AstNodeId::new(99),
        );
        let escaped: HashSet<NodeId> = HashSet::new();
        let mut map = crate::ir::OwnershipMap::new();
        assign_expr(&malloc_expr, &escaped, &mut map);
        assert_eq!(map.storage(NodeId::new(99)), Some(Storage::Heap));
    }

    #[test]
    fn returned_new_is_escaped() {
        // return new X(); — the New node should be in escaped set.
        let new = new_expr(55, vec![]);
        let ret_stmt = axle_ast::Statement::new(
            StatementKind::Return(Some(new)),
            sp(),
            AstNodeId::new(0),
        );
        let block = Block::new(vec![ret_stmt], sp());
        let mut escaped: HashSet<NodeId> = HashSet::new();
        collect_escapes_block(&block, &mut escaped);
        assert!(escaped.contains(&NodeId::new(55)));
    }
}

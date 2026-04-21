//! HIR-based escape analysis + stack promotion.
//!
//! Runs after the initial AST→HIR lowering to rewrite `HeapAlloc` nodes
//! to `StackAlloc` for objects that provably don't escape their declaring
//! function. This disconnects allocation decisions from the AST-based
//! `pass5_ownership::storage_strategy` and grounds them directly in the HIR.
//!
//! Two passes per function body:
//!
//! 1. **Escape collection** — free-function walk (read-only).
//!    Marks the `HirNodeId` of each `HeapAlloc` that appears in a position
//!    that forces it to outlive its declaring scope:
//!    - Returned from the function / block
//!    - Passed as an argument to a call (conservative: callee may store it)
//!    - Stored in a struct field (via field assignment or `StructInit`)
//!    - Placed in a collection (`ArrayInit`, `TupleInit`)
//!    - Thrown (propagates out of the function)
//!    - Passed to `spawn` (crosses task boundary)
//!
//! 2. **Stack promotion** (`StackPromoter` via `HirVisitMut`) — in-place
//!    rewrite. For every `HeapAlloc` whose `HirNodeId` is **not** in the
//!    escaped set, replace the kind with `StackAlloc`. The `ty` annotation
//!    is kept as-is: codegen dispatches on kind, not on type.

use axle_hir::{
    walk_hir_expr_mut, HirBlock, HirExpr, HirExprKind, HirLValue, HirNodeId, HirProgram, HirStmt,
    HirStmtKind, HirVisitMut,
};
use std::collections::HashSet;

/// Rewrite all non-escaped `HeapAlloc` nodes in `program` to `StackAlloc`.
///
/// Called from `build_with_ctx` after the full HIR is built.
pub fn promote_stack_allocations(program: &mut HirProgram) {
    for function in &mut program.functions {
        let escaped = collect_escaped_block(&function.body);
        StackPromoter { escaped }.visit_block(&mut function.body);
    }
    for lambda in &mut program.lambdas {
        let escaped = collect_escaped_block(&lambda.body);
        StackPromoter { escaped }.visit_block(&mut lambda.body);
    }
}

// ── Phase 1: Escape collection (read-only) ───────────────────────────────────

fn collect_escaped_block(block: &HirBlock) -> HashSet<HirNodeId> {
    let mut escaped = HashSet::new();
    collect_block(block, &mut escaped);
    escaped
}

/// If `expr` is a `HeapAlloc` (possibly behind a `Cast`), mark its id as
/// escaped.
fn mark_if_heap(expr: &HirExpr, escaped: &mut HashSet<HirNodeId>) {
    match &expr.kind {
        HirExprKind::HeapAlloc(_) => {
            escaped.insert(expr.id);
        }
        HirExprKind::Cast { expr: inner, .. } => mark_if_heap(inner, escaped),
        _ => {}
    }
}

fn collect_block(block: &HirBlock, escaped: &mut HashSet<HirNodeId>) {
    for stmt in &block.stmts {
        collect_stmt(stmt, escaped);
    }
    if let Some(result) = &block.result {
        // Block tail expression is like a return value — mark as escaped.
        mark_if_heap(result, escaped);
        collect_expr(result, escaped);
    }
}

fn collect_stmt(stmt: &HirStmt, escaped: &mut HashSet<HirNodeId>) {
    match &stmt.kind {
        HirStmtKind::Return(Some(e)) => {
            mark_if_heap(e, escaped);
            collect_expr(e, escaped);
        }
        HirStmtKind::Return(None) => {}
        HirStmtKind::Expression(e) => collect_expr(e, escaped),
        HirStmtKind::Throw(e) => {
            mark_if_heap(e, escaped);
            collect_expr(e, escaped);
        }
        HirStmtKind::Free(e) => collect_expr(e, escaped),
        HirStmtKind::SuperCall { args } => {
            for a in args {
                mark_if_heap(a, escaped);
                collect_expr(a, escaped);
            }
        }
        HirStmtKind::VariableDecl { init, .. } => {
            if let Some(e) = init {
                collect_expr(e, escaped);
            }
        }
        HirStmtKind::If { condition, then_block, else_block, else_if } => {
            collect_expr(condition, escaped);
            collect_block(then_block, escaped);
            if let Some(b) = else_block {
                collect_block(b, escaped);
            }
            if let Some(s) = else_if {
                collect_stmt(s, escaped);
            }
        }
        HirStmtKind::While { condition, body } => {
            collect_expr(condition, escaped);
            collect_block(body, escaped);
        }
        HirStmtKind::DoWhile { body, condition } => {
            collect_block(body, escaped);
            collect_expr(condition, escaped);
        }
        HirStmtKind::ForLoop { init, condition, update, body } => {
            if let Some(s) = init {
                collect_stmt(s, escaped);
            }
            if let Some(c) = condition {
                collect_expr(c, escaped);
            }
            if let Some(u) = update {
                collect_expr(u, escaped);
            }
            collect_block(body, escaped);
        }
        HirStmtKind::ForOf { iterable, body, .. }
        | HirStmtKind::ForIn { iterable, body, .. } => {
            collect_expr(iterable, escaped);
            collect_block(body, escaped);
        }
        HirStmtKind::Switch { value, cases, default } => {
            collect_expr(value, escaped);
            for case in cases {
                for v in &case.values {
                    collect_expr(v, escaped);
                }
                collect_block(&case.body, escaped);
            }
            if let Some(d) = default {
                collect_block(d, escaped);
            }
        }
        HirStmtKind::TryCatch { try_block, catches } => {
            collect_block(try_block, escaped);
            for c in catches {
                collect_block(&c.body, escaped);
            }
        }
        HirStmtKind::TryResources { resources, body } => {
            for r in resources {
                // Resource init is bound to a RAII scope — treat as escaping
                // (ownership transferred to the try-with-resources machinery).
                mark_if_heap(&r.init, escaped);
                collect_expr(&r.init, escaped);
            }
            collect_block(body, escaped);
        }
        HirStmtKind::Synchronized { lock, body } => {
            if let Some(l) = lock {
                collect_expr(l, escaped);
            }
            collect_block(body, escaped);
        }
        HirStmtKind::Defer(inner) => collect_stmt(inner, escaped),
        HirStmtKind::Block(b) => collect_block(b, escaped),
        HirStmtKind::Break | HirStmtKind::Continue | HirStmtKind::Unset(_) => {}
        HirStmtKind::NestedItem(_) | HirStmtKind::Error => {}
    }
}

fn collect_expr(expr: &HirExpr, escaped: &mut HashSet<HirNodeId>) {
    match &expr.kind {
        HirExprKind::Call { args, .. } => {
            // Conservative: any arg to a call may be stored by the callee.
            for a in args {
                mark_if_heap(a, escaped);
                collect_expr(a, escaped);
            }
        }
        HirExprKind::HeapAlloc(a)
        | HirExprKind::StackAlloc(a)
        | HirExprKind::SharedAlloc(a) => {
            // Constructor arguments may be stored in the newly allocated object.
            for arg in &a.args {
                mark_if_heap(arg, escaped);
                collect_expr(arg, escaped);
            }
        }
        HirExprKind::ArenaAlloc(a) => {
            for arg in &a.args {
                mark_if_heap(arg, escaped);
                collect_expr(arg, escaped);
            }
        }
        HirExprKind::StructInit { fields, .. } => {
            for f in fields {
                mark_if_heap(&f.value, escaped);
                collect_expr(&f.value, escaped);
            }
        }
        HirExprKind::ArrayInit(elems) | HirExprKind::TupleInit(elems) => {
            for e in elems {
                mark_if_heap(e, escaped);
                collect_expr(e, escaped);
            }
        }
        HirExprKind::Assign { target, value } => {
            if matches!(target, HirLValue::Field { .. }) {
                mark_if_heap(value, escaped);
            }
            collect_expr(value, escaped);
        }
        HirExprKind::Compound { target, value, .. } => {
            if matches!(target, HirLValue::Field { .. }) {
                mark_if_heap(value, escaped);
            }
            collect_expr(value, escaped);
        }
        HirExprKind::Spawn(inner) => {
            // Crosses task boundary — always escapes.
            mark_if_heap(inner, escaped);
            collect_expr(inner, escaped);
        }
        HirExprKind::Ternary { cond, then_expr, else_expr }
        | HirExprKind::If { cond, then_expr, else_expr } => {
            collect_expr(cond, escaped);
            // Both branches contribute the expression's value — mark conservatively.
            mark_if_heap(then_expr, escaped);
            mark_if_heap(else_expr, escaped);
            collect_expr(then_expr, escaped);
            collect_expr(else_expr, escaped);
        }
        // Transparent wrappers — propagate but don't themselves mark.
        HirExprKind::Cast { expr: inner, .. }
        | HirExprKind::TypeCheck { expr: inner, .. }
        | HirExprKind::Deref(inner)
        | HirExprKind::AddrOf(inner)
        | HirExprKind::RefcountInc(inner)
        | HirExprKind::RefcountDec(inner) => collect_expr(inner, escaped),
        HirExprKind::Field { receiver, .. } => collect_expr(receiver, escaped),
        HirExprKind::Index { receiver, idx } => {
            collect_expr(receiver, escaped);
            collect_expr(idx, escaped);
        }
        HirExprKind::ArithBinary(b) => {
            collect_expr(&b.lhs, escaped);
            collect_expr(&b.rhs, escaped);
        }
        HirExprKind::CmpBinary(b) => {
            collect_expr(&b.lhs, escaped);
            collect_expr(&b.rhs, escaped);
        }
        HirExprKind::LogicBinary(b) => {
            collect_expr(&b.lhs, escaped);
            collect_expr(&b.rhs, escaped);
        }
        HirExprKind::BitBinary(b) => {
            collect_expr(&b.lhs, escaped);
            collect_expr(&b.rhs, escaped);
        }
        HirExprKind::RangeBinary(r) => {
            collect_expr(&r.lo, escaped);
            collect_expr(&r.hi, escaped);
        }
        HirExprKind::StringConcat { parts } => {
            for p in parts {
                collect_expr(p, escaped);
            }
        }
        HirExprKind::Unary { operand, .. } => collect_expr(operand, escaped),
        HirExprKind::MallocArray { count, .. } => collect_expr(count, escaped),
        HirExprKind::Await { future, timeout } => {
            collect_expr(future, escaped);
            if let Some(t) = timeout {
                collect_expr(t, escaped);
            }
        }
        HirExprKind::Match { scrutinee, arms } => {
            collect_expr(scrutinee, escaped);
            for arm in arms {
                if let Some(g) = &arm.guard {
                    collect_expr(g, escaped);
                }
                collect_expr(&arm.body, escaped);
            }
        }
        HirExprKind::Block(b) | HirExprKind::AsyncBlock(b) => collect_block(b, escaped),
        // Leaves — no sub-expressions to walk.
        HirExprKind::IntLiteral(_)
        | HirExprKind::FloatLiteral(_)
        | HirExprKind::BoolLiteral(_)
        | HirExprKind::CharLiteral(_)
        | HirExprKind::StringLiteral(_)
        | HirExprKind::NullLiteral
        | HirExprKind::Local(_)
        | HirExprKind::Param(_)
        | HirExprKind::This
        | HirExprKind::Lambda(_)
        | HirExprKind::ScopedPath { .. }
        | HirExprKind::IncDec { .. }
        | HirExprKind::Error => {}
    }
}

// ── Phase 2: Stack promotion (mutable) ───────────────────────────────────────

struct StackPromoter {
    escaped: HashSet<HirNodeId>,
}

impl HirVisitMut for StackPromoter {
    fn visit_expr(&mut self, expr: &mut HirExpr) {
        // Walk children first so inner HeapAlloc nodes are also considered.
        walk_hir_expr_mut(self, expr);

        let is_promotable = matches!(&expr.kind, HirExprKind::HeapAlloc(_))
            && !self.escaped.contains(&expr.id);

        if is_promotable {
            // Swap out the kind in-place, carrying the shared alloc payload.
            let old = std::mem::replace(&mut expr.kind, HirExprKind::Error);
            if let HirExprKind::HeapAlloc(alloc) = old {
                expr.kind = HirExprKind::StackAlloc(alloc);
                // Type annotation is intentionally kept as HeapOwned: codegen
                // dispatches on kind (not ty), and stack-allocated class
                // instances are semantically still "owned" values.
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axle_common::Span;
    use axle_hir::{FunctionId, HirFunction, HirNodeId, HirProgram, HirStmt, HirType, HirTypeDef, TypeId};

    fn sp() -> Span {
        Span::dummy()
    }

    fn heap_node(id: u32, ty: TypeId) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(id),
            sp(),
            HirType::HeapOwned(Box::new(HirType::User(ty))),
            HirExprKind::HeapAlloc(axle_hir::HirAllocation { ty, args: vec![] }),
        )
    }

    fn make_program_with_body(body: HirBlock) -> HirProgram {
        let mut prog = HirProgram::new();
        prog.push_function(HirFunction {
            id: FunctionId::new(0),
            name: "f".into(),
            params: vec![],
            return_type: HirType::Unit,
            body,
            throws: vec![],
            is_async: false,
            is_native: false,
            locals: vec![],
            span: sp(),
        });
        prog
    }

    #[test]
    fn non_returned_heap_alloc_becomes_stack_alloc() {
        let ty = TypeId::new(0);
        let alloc = heap_node(1, ty);
        // `new Foo()` used as a stmt-expression (not returned, not passed anywhere).
        let body = HirBlock::new(
            vec![HirStmt::new(HirStmtKind::Expression(alloc), sp())],
            sp(),
        );
        let mut prog = make_program_with_body(body);
        promote_stack_allocations(&mut prog);
        let stmt = &prog.functions[0].body.stmts[0];
        if let HirStmtKind::Expression(e) = &stmt.kind {
            assert!(
                matches!(e.kind, HirExprKind::StackAlloc(_)),
                "expected StackAlloc, got {:?}",
                e.kind
            );
        } else {
            panic!("expected Expression stmt");
        }
    }

    #[test]
    fn returned_heap_alloc_stays_heap_alloc() {
        let ty = TypeId::new(0);
        let alloc = heap_node(2, ty);
        let body = HirBlock::new(
            vec![HirStmt::new(HirStmtKind::Return(Some(alloc)), sp())],
            sp(),
        );
        let mut prog = make_program_with_body(body);
        promote_stack_allocations(&mut prog);
        let stmt = &prog.functions[0].body.stmts[0];
        if let HirStmtKind::Return(Some(e)) = &stmt.kind {
            assert!(
                matches!(e.kind, HirExprKind::HeapAlloc(_)),
                "returned alloc must remain HeapAlloc"
            );
        } else {
            panic!("expected Return stmt");
        }
    }

    #[test]
    fn call_arg_heap_alloc_stays_heap_alloc() {
        use axle_hir::expr::HirCallTarget;
        use axle_hir::FunctionId;
        let ty = TypeId::new(0);
        let alloc = heap_node(3, ty);
        let call = HirExpr::new(
            HirNodeId::new(99),
            sp(),
            HirType::Unit,
            HirExprKind::Call {
                target: HirCallTarget::Function(FunctionId::new(0)),
                args: vec![alloc],
            },
        );
        let body = HirBlock::new(
            vec![HirStmt::new(HirStmtKind::Expression(call), sp())],
            sp(),
        );
        let mut prog = make_program_with_body(body);
        promote_stack_allocations(&mut prog);
        let stmt = &prog.functions[0].body.stmts[0];
        if let HirStmtKind::Expression(e) = &stmt.kind {
            if let HirExprKind::Call { args, .. } = &e.kind {
                assert!(
                    matches!(args[0].kind, HirExprKind::HeapAlloc(_)),
                    "call arg must remain HeapAlloc"
                );
            } else {
                panic!("expected Call");
            }
        }
    }
}

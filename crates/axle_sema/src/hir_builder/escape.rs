//! HIR-based escape analysis + stack promotion.
//!
//! Runs after the initial AST→HIR lowering to rewrite `HeapAlloc` nodes
//! to `StackAlloc` for objects that provably don't escape their declaring
//! function. This disconnects allocation decisions from the AST-based
//! `pass5_ownership::storage_strategy` and grounds them directly in the HIR.
//!
//! Two passes per function body:
//!
//! 1. **Escape collection** — read-only `HirVisit` walk. Marks the
//!    `HirNodeId` of each `HeapAlloc` that appears in a position that
//!    forces it to outlive its declaring scope:
//!    - Returned from the function / block tail expression
//!    - Thrown (propagates out of the function)
//!    - Passed as an argument to a call (conservative: callee may store it)
//!    - Stored in a struct field (via field assignment or `StructInit`)
//!    - Placed in a collection (`ArrayInit`, `TupleInit`)
//!    - Passed to `spawn` (crosses task boundary)
//!    - Bound to a `try-resources` declaration
//!    - Materialised as either branch of a `Ternary` / `If` expression
//!
//! 2. **Stack promotion** (`StackPromoter` via `HirVisitMut`) — in-place
//!    rewrite. For every `HeapAlloc` whose `HirNodeId` is **not** in the
//!    escaped set, replace the kind with `StackAlloc`. The `ty` annotation
//!    is kept as-is: codegen dispatches on kind, not on type.
//!
//! Audit v5 Phase J / §17.1: the collector used to be ~260 lines of
//! hand-rolled match cascades. It's now ~45 lines of `HirVisit`
//! overrides with recursion delegated to `walk_hir_*`.

use axle_hir::visitor::{walk_hir_block, walk_hir_expr, walk_hir_expr_mut, walk_hir_stmt, HirVisit};
use axle_hir::{
    HirBlock, HirExpr, HirExprKind, HirLValue, HirNodeId, HirProgram, HirStmt, HirStmtKind,
    HirVisitMut,
};
use std::collections::HashSet;

/// Rewrite all non-escaped `HeapAlloc` nodes in `program` to `StackAlloc`.
///
/// Called from `build_with_ctx` after the full HIR is built.
///
/// Audit §5.7: the old implementation cloned `stdlib_handle_classes`
/// once per function (and per lambda), even though `StackPromoter`
/// only reads the set. Split `program` so we can borrow the set and
/// mutably iterate bodies concurrently.
pub fn promote_stack_allocations(program: &mut HirProgram) {
    let HirProgram {
        functions,
        lambdas,
        stdlib_handle_classes,
        ..
    } = program;
    for function in functions.iter_mut() {
        let escaped = collect_escaped_block(&function.body);
        StackPromoter {
            escaped,
            stdlib_handle_classes,
        }
        .visit_block(&mut function.body);
    }
    for lambda in lambdas.iter_mut() {
        let escaped = collect_escaped_block(&lambda.body);
        StackPromoter {
            escaped,
            stdlib_handle_classes,
        }
        .visit_block(&mut lambda.body);
    }
}

// ── Phase 1: Escape collection (read-only, HirVisit-based) ───────────────────

fn collect_escaped_block(block: &HirBlock) -> HashSet<HirNodeId> {
    let mut collector = EscapeCollector::default();
    collector.visit_block(block);
    collector.escaped
}

#[derive(Default)]
struct EscapeCollector {
    escaped: HashSet<HirNodeId>,
}

impl EscapeCollector {
    /// Peel through `Cast` wrappers and mark the underlying node if it
    /// is a `HeapAlloc`.
    fn mark_if_heap(&mut self, expr: &HirExpr) {
        match &expr.kind {
            HirExprKind::HeapAlloc(_) => {
                self.escaped.insert(expr.id);
            }
            HirExprKind::Cast(c) => self.mark_if_heap(&c.expr),
            _ => {}
        }
    }
}

impl HirVisit for EscapeCollector {
    fn visit_block(&mut self, block: &HirBlock) {
        // The block's tail expression acts like a return value — an
        // escape point for whatever `HeapAlloc` materialises there.
        if let Some(result) = &block.result {
            self.mark_if_heap(result);
        }
        walk_hir_block(self, block);
    }

    fn visit_stmt(&mut self, stmt: &HirStmt) {
        match &stmt.kind {
            HirStmtKind::Return(Some(e)) | HirStmtKind::Throw(e) => self.mark_if_heap(e),
            HirStmtKind::SuperCall(sc) => {
                for a in &sc.args {
                    self.mark_if_heap(a);
                }
            }
            HirStmtKind::TryResources(tr) => {
                for r in &tr.resources {
                    // Ownership transferred to the try-with-resources machinery.
                    self.mark_if_heap(&r.init);
                }
            }
            _ => {}
        }
        walk_hir_stmt(self, stmt);
    }

    fn visit_expr(&mut self, expr: &HirExpr) {
        match &expr.kind {
            HirExprKind::Call(c) => {
                // Conservative: any arg to a call may be stored by the callee.
                for a in &c.args {
                    self.mark_if_heap(a);
                }
            }
            HirExprKind::HeapAlloc(a)
            | HirExprKind::StackAlloc(a)
            | HirExprKind::SharedAlloc(a) => {
                for arg in &a.args {
                    self.mark_if_heap(arg);
                }
            }
            HirExprKind::ArenaAlloc(a) => {
                for arg in &a.args {
                    self.mark_if_heap(arg);
                }
            }
            HirExprKind::StructInit(s) => {
                for f in &s.fields {
                    self.mark_if_heap(&f.value);
                }
            }
            HirExprKind::ArrayInit(xs) | HirExprKind::TupleInit(xs) => {
                for x in xs {
                    self.mark_if_heap(x);
                }
            }
            HirExprKind::Assign(a) if matches!(a.target, HirLValue::Field { .. }) => {
                self.mark_if_heap(&a.value);
            }
            HirExprKind::Compound(c) if matches!(c.target, HirLValue::Field { .. }) => {
                self.mark_if_heap(&c.value);
            }
            HirExprKind::Spawn(inner) => self.mark_if_heap(inner),
            HirExprKind::Ternary(c) | HirExprKind::If(c) => {
                self.mark_if_heap(&c.then_expr);
                self.mark_if_heap(&c.else_expr);
            }
            _ => {}
        }
        walk_hir_expr(self, expr);
    }
}

// ── Phase 2: Stack promotion (mutable) ───────────────────────────────────────

struct StackPromoter<'h> {
    escaped: HashSet<HirNodeId>,
    stdlib_handle_classes: &'h HashSet<axle_hir::TypeId>,
}

impl<'h> HirVisitMut for StackPromoter<'h> {
    fn visit_expr(&mut self, expr: &mut HirExpr) {
        // Walk children first so inner HeapAlloc nodes are also considered.
        walk_hir_expr_mut(self, expr);

        // Stdlib handle classes never allocate a real struct — the
        // LLVM value is a registry `i32` handed back by
        // `__axle_stdlib_..._new(args)`. Promoting them to
        // `StackAlloc` would make codegen's stack path materialise a
        // struct instead of emitting the direct FFI call, so skip.
        let alloc_ty = match &expr.kind {
            HirExprKind::HeapAlloc(a) => Some(a.ty),
            _ => None,
        };
        let is_stdlib_handle = alloc_ty
            .map(|t| self.stdlib_handle_classes.contains(&t))
            .unwrap_or(false);
        let is_promotable = matches!(&expr.kind, HirExprKind::HeapAlloc(_))
            && !self.escaped.contains(&expr.id)
            && !is_stdlib_handle;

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
    use axle_hir::{FunctionId, HirFunction, HirNodeId, HirProgram, HirStmt, HirType, TypeId};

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
        let ty = TypeId::new(0);
        let alloc = heap_node(3, ty);
        let call = HirExpr::new(
            HirNodeId::new(99),
            sp(),
            HirType::Unit,
            HirExprKind::Call(axle_hir::HirCallExpr {
                target: HirCallTarget::Function(FunctionId::new(0)),
                args: vec![alloc],
            }),
        );
        let body = HirBlock::new(
            vec![HirStmt::new(HirStmtKind::Expression(call), sp())],
            sp(),
        );
        let mut prog = make_program_with_body(body);
        promote_stack_allocations(&mut prog);
        let stmt = &prog.functions[0].body.stmts[0];
        if let HirStmtKind::Expression(e) = &stmt.kind {
            if let HirExprKind::Call(c) = &e.kind {
                assert!(
                    matches!(c.args[0].kind, HirExprKind::HeapAlloc(_)),
                    "call arg must remain HeapAlloc"
                );
            } else {
                panic!("expected Call");
            }
        }
    }
}

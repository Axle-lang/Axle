//! HIR-based escape analysis + stack promotion.
//!
//! Runs after the initial AST→HIR lowering to rewrite `HeapAlloc`
//! nodes to `StackAlloc` for objects that provably don't escape
//! their declaring function. Allocation decisions are grounded in
//! the HIR rather than the AST.
//!
//! Two passes per function body:
//!
//! 1. **Escape collection** — read-only `HirVisit` walk. Marks the
//!    `HirNodeId` of each `HeapAlloc` that appears in a position
//!    that forces it to outlive its declaring scope:
//!    - Returned from the function / block tail expression
//!    - Thrown (propagates out of the function)
//!    - Passed as an argument to a call (conservative: callee may store it)
//!    - Stored in a struct field (via field assignment or `StructInit`)
//!    - Placed in a collection (`ArrayInit`, `TupleInit`)
//!    - Passed to `spawn` (crosses task boundary)
//!    - Bound to a `try-resources` declaration
//!    - Materialised as either branch of a `Ternary` / `If` expression
//!
//! 2. **Stack promotion** (`StackPromoter` via `HirVisitMut`) —
//!    in-place rewrite. For every `HeapAlloc` whose `HirNodeId` is
//!    **not** in the escaped set, replace the kind with `StackAlloc`.
//!    The `ty` annotation is kept as-is: codegen dispatches on kind,
//!    not on type.

use axle_common::OwnershipKind;
use axle_hir::visitor::{
    walk_hir_block, walk_hir_expr, walk_hir_expr_mut, walk_hir_stmt, HirVisit,
};
use axle_hir::{
    expr::HirCallTarget, HirBlock, HirExpr, HirExprKind, HirLValue, HirNodeId, HirProgram, HirStmt,
    HirStmtKind, HirVisitMut,
};
use std::collections::HashSet;

/// Per-callee ownership map indexed by `FunctionId.0`. Built once
/// per pass so the per-function inner loop can answer "is param i
/// of callee f Borrowed?" in O(1) without re-borrowing the
/// `functions` vec (which we already split mutably).
type CalleeOwnershipMap = Vec<Vec<OwnershipKind>>;

/// Rewrite all non-escaped `HeapAlloc` nodes in `program` to `StackAlloc`.
///
/// Called from `build_with_ctx` after the full HIR is built.
/// Splits `program` so `stdlib_handle_classes` can be borrowed
/// while function / lambda bodies are iterated mutably.
pub fn promote_stack_allocations(program: &mut HirProgram) {
    // Snapshot the callee param ownership once. This unblocks the
    // per-function loop from re-borrowing `program.functions`
    // immutably while it already holds a mutable borrow.
    let callee_ownership: CalleeOwnershipMap = program
        .functions
        .iter()
        .map(|f| f.params.iter().map(|p| p.ownership).collect())
        .collect();

    let HirProgram {
        functions,
        lambdas,
        stdlib_handle_classes,
        ..
    } = program;
    for function in functions.iter_mut() {
        let escaped = collect_escaped_block(&function.body, &callee_ownership);
        StackPromoter {
            escaped,
            stdlib_handle_classes,
        }
        .visit_block(&mut function.body);
    }
    for lambda in lambdas.iter_mut() {
        let escaped = collect_escaped_block(&lambda.body, &callee_ownership);
        StackPromoter {
            escaped,
            stdlib_handle_classes,
        }
        .visit_block(&mut lambda.body);
    }
}

// ── Phase 1: Escape collection (read-only, HirVisit-based) ───────────────────

fn collect_escaped_block(
    block: &HirBlock,
    callee_ownership: &CalleeOwnershipMap,
) -> HashSet<HirNodeId> {
    let mut collector = EscapeCollector {
        escaped: HashSet::new(),
        callee_ownership,
    };
    collector.visit_block(block);
    collector.escaped
}

struct EscapeCollector<'a> {
    escaped: HashSet<HirNodeId>,
    callee_ownership: &'a CalleeOwnershipMap,
}

impl<'a> EscapeCollector<'a> {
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

    /// Audit P5 Tâche E: a borrowed/mutable parameter cannot
    /// outlive the call (the callee never gets to store it past
    /// return), so a `HeapAlloc` passed in that slot doesn't
    /// escape the caller's frame. Owned/Shared/unspecified stay
    /// conservative — the callee may park them in a long-lived
    /// container.
    ///
    /// `None` (unknown callee, out-of-bounds param index) falls
    /// back to the conservative "must escape" path.
    fn callee_keeps_arg(&self, callee_fid: u32, arg_index: usize) -> bool {
        // Unknown callee → must-escape (conservative). The earlier
        // `return false` here was the inverse: it claimed "ne garde
        // pas" on missing metadata and let `StackPromoter` promote a
        // `HeapAlloc` whose argument might genuinely outlive the
        // caller's frame. Aligning the unknown-callee path with the
        // documented "must escape" fallback fixes that.
        let Some(params) = self.callee_ownership.get(callee_fid as usize) else {
            return true;
        };
        match params.get(arg_index) {
            Some(OwnershipKind::Borrowed) | Some(OwnershipKind::Mutable) => false,
            Some(OwnershipKind::Owned) | Some(OwnershipKind::Shared) | None => true,
        }
    }
}

impl<'a> HirVisit for EscapeCollector<'a> {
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
                // Audit P5 Tâche E: only mark args that the callee
                // could plausibly store. Borrowed / Mutable params
                // can't outlive the call, so a `HeapAlloc` passed
                // in those slots is free to live on the caller's
                // stack. Other targets (Constructor, Method,
                // Builtin, …) keep the legacy conservative path
                // because they have no `HirParameter` list.
                if let HirCallTarget::Function(fid) = c.target {
                    for (i, arg) in c.args.iter().enumerate() {
                        if self.callee_keeps_arg(fid.0, i) {
                            self.mark_if_heap(arg);
                        }
                    }
                } else {
                    for a in &c.args {
                        self.mark_if_heap(a);
                    }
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
            HirExprKind::ArrayRepeat { value, .. } => {
                self.mark_if_heap(value);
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
    use axle_diagnostics::Span;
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
            kind: axle_hir::HirFunctionKind::Free,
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

    /// Audit P5 Tâche E: passing a `HeapAlloc` to a callee whose
    /// param is `Borrowed` / `Mutable` must NOT mark it as
    /// escaped — the callee can't outlive the call. Without this
    /// fix, `manhattan(p: Point)` would force every `new Point(…)`
    /// argument onto the heap.
    #[test]
    fn call_arg_to_borrowed_param_promotes_to_stack() {
        use axle_common::OwnershipKind;
        use axle_hir::expr::HirCallTarget;
        use axle_hir::{HirParameter, ParamId};
        let ty = TypeId::new(0);
        let alloc = heap_node(7, ty);
        let call = HirExpr::new(
            HirNodeId::new(101),
            sp(),
            HirType::Unit,
            HirExprKind::Call(axle_hir::HirCallExpr {
                // Caller is fid=0, callee is a separate fid=1 with a Borrowed param.
                target: HirCallTarget::Function(FunctionId::new(1)),
                args: vec![alloc],
            }),
        );
        let body = HirBlock::new(
            vec![HirStmt::new(HirStmtKind::Expression(call), sp())],
            sp(),
        );
        let mut prog = make_program_with_body(body);
        // Push a callee `manhattan(p: Point)` with a Borrowed param.
        prog.push_function(HirFunction {
            kind: axle_hir::HirFunctionKind::Free,
            id: FunctionId::new(1),
            name: "manhattan".into(),
            params: vec![HirParameter {
                id: ParamId::new(0),
                name: "p".into(),
                ty: HirType::User(ty),
                ownership: OwnershipKind::Borrowed,
                noalias: false,
                span: sp(),
                slot_class: axle_hir::SlotClass::default(),
            }],
            return_type: HirType::Unit,
            body: HirBlock::new(vec![], sp()),
            throws: vec![],
            is_async: false,
            is_native: false,
            locals: vec![],
            span: sp(),
        });

        promote_stack_allocations(&mut prog);
        let stmt = &prog.functions[0].body.stmts[0];
        let HirStmtKind::Expression(e) = &stmt.kind else {
            panic!("expected Expression stmt");
        };
        let HirExprKind::Call(c) = &e.kind else {
            panic!("expected Call");
        };
        assert!(
            matches!(c.args[0].kind, HirExprKind::StackAlloc(_)),
            "Borrowed-param arg must be promoted to StackAlloc; got {:?}",
            c.args[0].kind
        );
    }

    /// Regression guard: an `own` param keeps the conservative
    /// behaviour — the callee can transfer ownership into a
    /// long-lived container, so the caller can't reuse the slot.
    #[test]
    fn call_arg_to_owned_param_stays_heap_alloc() {
        use axle_common::OwnershipKind;
        use axle_hir::expr::HirCallTarget;
        use axle_hir::{HirParameter, ParamId};
        let ty = TypeId::new(0);
        let alloc = heap_node(11, ty);
        let call = HirExpr::new(
            HirNodeId::new(202),
            sp(),
            HirType::Unit,
            HirExprKind::Call(axle_hir::HirCallExpr {
                target: HirCallTarget::Function(FunctionId::new(1)),
                args: vec![alloc],
            }),
        );
        let body = HirBlock::new(
            vec![HirStmt::new(HirStmtKind::Expression(call), sp())],
            sp(),
        );
        let mut prog = make_program_with_body(body);
        prog.push_function(HirFunction {
            kind: axle_hir::HirFunctionKind::Free,
            id: FunctionId::new(1),
            name: "consume".into(),
            params: vec![HirParameter {
                id: ParamId::new(0),
                name: "p".into(),
                ty: HirType::User(ty),
                ownership: OwnershipKind::Owned,
                span: sp(),
                noalias: false,
                slot_class: axle_hir::SlotClass::default(),
            }],
            return_type: HirType::Unit,
            body: HirBlock::new(vec![], sp()),
            throws: vec![],
            is_async: false,
            is_native: false,
            locals: vec![],
            span: sp(),
        });

        promote_stack_allocations(&mut prog);
        let stmt = &prog.functions[0].body.stmts[0];
        let HirStmtKind::Expression(e) = &stmt.kind else {
            panic!("expected Expression stmt");
        };
        let HirExprKind::Call(c) = &e.kind else {
            panic!("expected Call");
        };
        assert!(
            matches!(c.args[0].kind, HirExprKind::HeapAlloc(_)),
            "Owned-param arg must remain HeapAlloc; got {:?}",
            c.args[0].kind
        );
    }
}

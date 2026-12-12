//! Whole-program `Weak<T>` usage analysis — proves a program creates no
//! weak references, unlocking the direct last-strong-drop free.
//!
//! Entry: a whole [`HirProgram`]. Exit: [`HirProgram::program_weak_free`] —
//! `true` iff no `Weak<T>` can ever exist at runtime.
//!
//! # Why it exists
//!
//! Every shared object carries a weak count that the last strong drop
//! decrements (atomically, with an `Acquire` fence) through
//! `axle_shared_free`, coordinating with a concurrent `Weak` drop. A `Weak`
//! only ever comes from `downgrade` (`HirExprKind::Downgrade`), and
//! the stdlib is itself `Weak`-free (it never downgrades, so nothing creates
//! a weak reference behind the FFI). So if the **user** program contains no
//! `Downgrade` node and no `HeapWeak` type, every shared object's weak count
//! is invariably `1`: the last strong reference owns the block outright and
//! codegen can release it with a bare `axle_shared_dealloc` (`dealloc`),
//! skipping the atomic decrement + fence.
//!
//! # Soundness
//!
//! Conservative by construction: any `Downgrade` node **or** any `HeapWeak`
//! type occurrence (a field, a signature, a local, an expression) flips the
//! flag off, so the full weak-aware `axle_shared_free` is kept whenever a
//! weak reference could exist. The result is stored positively
//! (`program_weak_free`), so an un-run analysis leaves it `false` — the safe
//! default. Missing a weak use here would free a block out from under a live
//! `Weak` (use-after-free), so every rule errs toward `false`.

use axle_hir::expr::{HirExpr, HirExprKind};
use axle_hir::program::{HirProgram, HirTypeDef};
use axle_hir::visitor::{walk_hir_block, walk_hir_expr, HirVisit};

/// Set [`HirProgram::program_weak_free`] — `true` iff no `Weak<T>` can exist.
pub(crate) fn run(program: &mut HirProgram) {
    let weak_free = !uses_weak(program);
    program.set_program_weak_free(weak_free);
}

/// `true` if any `HeapWeak` type or `Downgrade` node appears anywhere in the
/// program — the conservative "a weak reference could exist" predicate.
fn uses_weak(program: &HirProgram) -> bool {
    // Weak in a type definition's fields (a struct/class/exception holding a
    // `Weak<T>` slot).
    for (_, def) in program.types.iter() {
        let fields = match def {
            HirTypeDef::Struct { fields, .. }
            | HirTypeDef::Class { fields, .. }
            | HirTypeDef::Exception { fields, .. } => fields,
            _ => continue,
        };
        if fields.iter().any(|f| f.ty.mentions_weak()) {
            return true;
        }
    }

    // Weak in a signature / local, or a `Downgrade` node in a body.
    let mut scanner = WeakScanner { found: false };
    for f in &program.functions {
        if f.return_type.mentions_weak()
            || f.params.iter().any(|p| p.ty.mentions_weak())
            || f.locals.iter().any(|l| l.ty.mentions_weak())
        {
            return true;
        }
        walk_hir_block(&mut scanner, &f.body);
        if scanner.found {
            return true;
        }
    }
    false
}

/// Flags the first `Downgrade` node or `HeapWeak`-typed expression. Only
/// `visit_expr` is overridden; the default descent reaches a `Downgrade`
/// nested anywhere in the body.
struct WeakScanner {
    found: bool,
}

impl HirVisit for WeakScanner {
    fn visit_expr(&mut self, expr: &HirExpr) {
        if self.found {
            return;
        }
        if matches!(expr.kind, HirExprKind::Downgrade(_)) || expr.ty.mentions_weak() {
            self.found = true;
            return;
        }
        walk_hir_expr(self, expr);
    }
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir_core::ids::{FunctionId, HirNodeId, LocalId, TypeId};
    use axle_hir_core::naming::Visibility;
    use axle_hir_core::ty::HirType;
    use axle_hir_core::verdict::HirFunctionKind;

    use axle_hir::expr::HirExpr;
    use axle_hir::program::{HirField, HirFunction};
    use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind};

    use super::*;

    fn empty_fn(body: HirBlock) -> HirFunction {
        HirFunction {
            kind: HirFunctionKind::Free,
            id: FunctionId::new(0),
            name: "f".into(),
            body,
            span: Span::dummy(),
            ..Default::default()
        }
    }

    // A program with no `Weak` anywhere is weak-free — the drop can dealloc
    // directly.
    #[test]
    fn test_shared_weak_usage_no_weak_is_weak_free() {
        let mut p = HirProgram::new();
        p.push_function(empty_fn(HirBlock::new(vec![], Span::dummy())));
        run(&mut p);
        assert!(p.program_weak_free);
    }

    // A `Downgrade` node anywhere forces the weak-aware free (a `Weak` exists).
    #[test]
    fn test_shared_weak_usage_downgrade_node_blocks() {
        let mut p = HirProgram::new();
        let shared = HirExpr::new(
            HirNodeId::new(1),
            Span::dummy(),
            HirType::HeapShared(Box::new(HirType::User(TypeId::new(0)))),
            HirExprKind::Local(LocalId::new(0)),
        );
        let downgrade = HirExpr::new(
            HirNodeId::new(2),
            Span::dummy(),
            HirType::HeapWeak(Box::new(HirType::User(TypeId::new(0)))),
            HirExprKind::Downgrade(Box::new(shared)),
        );
        let body = HirBlock::new(
            vec![HirStmt::new(
                HirStmtKind::Expression(downgrade),
                Span::dummy(),
            )],
            Span::dummy(),
        );
        p.push_function(empty_fn(body));
        run(&mut p);
        assert!(!p.program_weak_free);
    }

    // A `HeapWeak` type in a field forces the weak-aware free even with no
    // `Downgrade` node in sight (the value came from one elsewhere).
    #[test]
    fn test_shared_weak_usage_weak_field_blocks() {
        let mut p = HirProgram::new();
        p.push_type(HirTypeDef::Class {
            name: "Holder".into(),
            base: None,
            traits: Vec::new(),
            fields: vec![HirField {
                name: "w".into(),
                ty: HirType::HeapWeak(Box::new(HirType::User(TypeId::new(0)))),
                span: Span::dummy(),
                visibility: Visibility::Public,
            }],
            methods: Vec::new(),
            type_params: Vec::new(),
            type_args: Vec::new(),
            template_id: None,
            span: Span::dummy(),
            facts: Default::default(),
        });
        run(&mut p);
        assert!(!p.program_weak_free);
    }
}

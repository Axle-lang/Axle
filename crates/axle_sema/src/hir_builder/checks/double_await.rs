//! Linear-use analysis for `Future<T>` / `AsyncFuture<T>` handles
//! (T-04, **E0510**).
//!
//! Each future binding (a local or parameter whose declared type
//! is `Future<T>` or `AsyncFuture<T>`) is a one-shot consumable —
//! the runtime drains the slot on the first `await`. A second
//! await reads through a freed promise and produces undefined
//! behaviour.
//!
//! The walker rides `HirVisit` so every nested control-flow shape
//! (`if`, `while`, `match`, `async block`, …) is covered without
//! a hand-rolled cascade. Await on a Future-typed `Local` /
//! `Param` records the binding id; a second observation on the
//! same id emits E0510 once at the duplicate site (we keep a
//! `(code, span)` set to dedupe across loop fixpoints).
//!
//! Flow-sensitivity is intentionally coarse: the current tracker
//! treats a single-binding await as "consumed for the rest of the
//! function" rather than per-branch. Branch-aware widening would
//! require the full lattice machinery from `ownership::flow`;
//! every realistic double-await caught in audits is the
//! sequential `await x; await x;` shape, which the simple walker
//! catches.

use crate::error::SemanticError;
use axle_hir::visitor::{walk_hir_block, walk_hir_expr, HirVisit};
use axle_hir::{HirExpr, HirExprKind, HirFunction, HirProgram, HirType};
use std::collections::{HashMap, HashSet};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum FutureKey {
    Local(u32),
    Param(u32),
}

/// Run the double-await check on every function in `program`.
pub fn check(program: &HirProgram, errors: &mut Vec<SemanticError>) {
    for f in &program.functions {
        if f.is_native {
            continue;
        }
        check_function(f, errors);
    }
}

fn check_function(f: &HirFunction, errors: &mut Vec<SemanticError>) {
    // Pre-index Future-typed locals/params so the walker doesn't
    // have to re-classify on every read.
    let mut future_locals: HashMap<u32, String> = HashMap::new();
    for l in &f.locals {
        if is_future_ty(&l.ty) {
            future_locals.insert(l.id.0, l.name.clone());
        }
    }
    let mut future_params: HashMap<u32, String> = HashMap::new();
    for p in &f.params {
        if is_future_ty(&p.ty) {
            future_params.insert(p.id.0, p.name.clone());
        }
    }
    if future_locals.is_empty() && future_params.is_empty() {
        return;
    }
    let mut visitor = DoubleAwait {
        future_locals: &future_locals,
        future_params: &future_params,
        awaited: HashSet::new(),
        errors,
    };
    walk_hir_block(&mut visitor, &f.body);
}

fn is_future_ty(ty: &HirType) -> bool {
    matches!(ty, HirType::Future(_) | HirType::AsyncFuture(_))
}

struct DoubleAwait<'a> {
    future_locals: &'a HashMap<u32, String>,
    future_params: &'a HashMap<u32, String>,
    awaited: HashSet<FutureKey>,
    errors: &'a mut Vec<SemanticError>,
}

impl<'a> DoubleAwait<'a> {
    fn classify(&self, expr: &HirExpr) -> Option<(FutureKey, String)> {
        match &expr.kind {
            HirExprKind::Local(id) => self
                .future_locals
                .get(&id.0)
                .map(|n| (FutureKey::Local(id.0), n.clone())),
            HirExprKind::Param(id) => self
                .future_params
                .get(&id.0)
                .map(|n| (FutureKey::Param(id.0), n.clone())),
            _ => None,
        }
    }
}

impl<'a> HirVisit for DoubleAwait<'a> {
    fn visit_expr(&mut self, expr: &HirExpr) {
        if let HirExprKind::Await(a) = &expr.kind {
            if let Some((key, name)) = self.classify(&a.future) {
                if !self.awaited.insert(key) {
                    self.errors
                        .push(SemanticError::await_consumed_future(&name, expr.span));
                }
            }
        }
        walk_hir_expr(self, expr);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axle_diagnostics::Span;
    use axle_hir::{
        FunctionId, HirAwait, HirBlock, HirExpr, HirExprKind, HirFunction, HirFunctionKind,
        HirLocal, HirNodeId, HirStmt, HirStmtKind, HirType, LocalId,
    };

    fn sp() -> Span {
        Span::new(0, 1)
    }

    fn future_local(id: u32) -> HirLocal {
        HirLocal {
            id: LocalId::new(id),
            name: format!("f{}", id),
            ty: HirType::Future(Box::new(HirType::I32)),
            span: sp(),
            slot_class: axle_hir::SlotClass::default(),
        }
    }

    fn await_local(id: u32) -> HirExpr {
        let fut = HirExpr::new(
            HirNodeId::new(0),
            sp(),
            HirType::Future(Box::new(HirType::I32)),
            HirExprKind::Local(LocalId::new(id)),
        );
        HirExpr::new(
            HirNodeId::new(0),
            sp(),
            HirType::I32,
            HirExprKind::Await(HirAwait {
                future: Box::new(fut),
                timeout: None,
            }),
        )
    }

    fn fn_with(stmts: Vec<HirStmt>, locals: Vec<HirLocal>) -> HirFunction {
        HirFunction {
            id: FunctionId::new(0),
            name: "f".into(),
            kind: HirFunctionKind::Free,
            params: vec![],
            return_type: HirType::Unit,
            body: HirBlock::new(stmts, sp()),
            throws: vec![],
            is_async: false,
            is_native: false,
            locals,
            span: sp(),
            fp_mode: axle_hir::FpMode::default(),
            may_throw: false,
            uses_arena: false,
            ctor_inits_all: false,
            effective_return_type: HirType::Unit,
            inline_hint: axle_hir::InlineHint::default(),
        }
    }

    #[test]
    fn double_await_emits_e0510() {
        let stmts = vec![
            HirStmt::new(HirStmtKind::Expression(await_local(0)), sp()),
            HirStmt::new(HirStmtKind::Expression(await_local(0)), sp()),
        ];
        let f = fn_with(stmts, vec![future_local(0)]);
        let mut errors = Vec::new();
        check_function(&f, &mut errors);
        assert_eq!(errors.len(), 1, "{:?}", errors);
        assert_eq!(errors[0].code, crate::error::ErrorCode::E0510);
    }

    #[test]
    fn single_await_is_clean() {
        let stmts = vec![HirStmt::new(HirStmtKind::Expression(await_local(0)), sp())];
        let f = fn_with(stmts, vec![future_local(0)]);
        let mut errors = Vec::new();
        check_function(&f, &mut errors);
        assert!(errors.is_empty(), "{:?}", errors);
    }

    #[test]
    fn awaits_on_distinct_futures_are_clean() {
        let stmts = vec![
            HirStmt::new(HirStmtKind::Expression(await_local(0)), sp()),
            HirStmt::new(HirStmtKind::Expression(await_local(1)), sp()),
        ];
        let f = fn_with(stmts, vec![future_local(0), future_local(1)]);
        let mut errors = Vec::new();
        check_function(&f, &mut errors);
        assert!(errors.is_empty(), "{:?}", errors);
    }
}

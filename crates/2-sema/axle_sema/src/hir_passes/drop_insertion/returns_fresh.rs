//! Per-function "returns a freshly-allocated owned object" analysis.
//!
//! A `let m = make();` binding whose `make()` returns an `own T` heap
//! object is the caller's to free — unless `make` returns an **alias**
//! (`return this;` builder chaining, a returned parameter, a borrow):
//! then `m` shares storage the callee's owner already frees, and a
//! scope-exit teardown of `m` would double-free (or, for a stack-promoted
//! receiver, `libc::free` a stack pointer — a crash).
//!
//! This analysis stamps, per `FunctionId`, whether **every** return path
//! yields a *fresh* owned allocation (a `new T()` the caller now solely
//! owns), so the drop-insertion pass can register the `Call`-inited
//! binding only when that is proven. It is deliberately conservative:
//! anything it cannot prove fresh (a returned `self` / parameter / field,
//! a native body with no visible `new`) classifies as **not** fresh, so
//! the binding is left un-freed (a memory-safe leak) rather than risk a
//! double-free.

use crate::hir_passes::escape::{OriginMap, OriginVariants};
use axle_hir::visitor::{walk_hir_stmt, HirVisit};
use axle_hir::{HirExpr, HirExprKind, HirFunction, HirProgram, HirStmt, HirStmtKind, HirType};

/// `true` at index `fid.0` when that function provably returns a freshly
/// allocated owned heap object on every return path. Consumed by
/// `handle_stmt` to decide whether a `let m = f()` binding owns its
/// result and must free it at scope exit.
pub(super) fn compute(program: &HirProgram) -> Vec<bool> {
    program
        .functions
        .iter()
        .map(returns_only_fresh_owned)
        .collect()
}

/// `true` when `f`'s declared return is an `own T` heap object and every
/// `return` (plus the body tail) yields a fresh allocation. A function
/// with no return at all (e.g. an `extern "C"` declaration) is **not** fresh.
fn returns_only_fresh_owned(f: &HirFunction) -> bool {
    if !matches!(f.return_type, HirType::HeapOwned(_)) {
        return false;
    }
    // `HeapOnly` origins: `lookup_local` answers Some *iff* the local was
    // initialised from a `HeapAlloc` — exactly the "returns a local that
    // is a fresh heap object" case, excluding stack / arena / shared
    // backings (which a returned binding can never legally be anyway).
    let origins = OriginMap::build(&f.body, OriginVariants::HeapOnly);
    let mut v = FreshReturnVisitor {
        origins: &origins,
        all_fresh: true,
        saw_return: false,
    };
    axle_hir::visitor::walk_hir_block(&mut v, &f.body);
    // The function body's own tail expression is a return value too;
    // nested block tails are intermediate values and are not.
    if let Some(tail) = &f.body.result {
        v.saw_return = true;
        if !is_fresh_owned(tail, &origins) {
            v.all_fresh = false;
        }
    }
    v.saw_return && v.all_fresh
}

/// `true` when `e` is a freshly-allocated owned object: a `new T()`
/// (`HeapAlloc`), or a local whose origin is one **and which is never
/// reassigned**. A `self` / parameter / field / any other shape is an alias
/// or a derived value — not fresh.
///
/// The reassignment guard is load-bearing for soundness: a local reassigned
/// after its `let`-init (`let m = new T(); …; m = other; return m;`) no longer
/// provably holds the fresh allocation its origin records — `other` may be an
/// aliased parameter / borrow the caller still owns. Trusting the stale origin
/// would stamp the function fresh, and drop-insertion would free the caller's
/// `let x = f()` binding at scope exit → a double-free. Treating a reassigned
/// local as not-fresh keeps the failure on the safe side (a leak).
fn is_fresh_owned(e: &HirExpr, origins: &OriginMap) -> bool {
    match &e.kind {
        HirExprKind::HeapAlloc(_) => true,
        HirExprKind::Cast(c) => is_fresh_owned(&c.expr, origins),
        HirExprKind::Local(id) => {
            origins.lookup_local(id.0).is_some() && !origins.local_is_reassigned(id.0)
        }
        _ => false,
    }
}

struct FreshReturnVisitor<'a> {
    origins: &'a OriginMap,
    all_fresh: bool,
    saw_return: bool,
}

impl HirVisit for FreshReturnVisitor<'_> {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        if let HirStmtKind::Return(Some(e)) = &stmt.kind {
            self.saw_return = true;
            if !is_fresh_owned(e, self.origins) {
                self.all_fresh = false;
            }
        }
        walk_hir_stmt(self, stmt);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axle_common::Mutability;
    use axle_diagnostics::Span;
    use axle_hir::{
        FunctionId, HirAllocation, HirAssignExpr, HirBlock, HirExpr, HirExprKind, HirFunctionKind,
        HirLValue, HirNodeId, HirStmt, HirStmtKind, HirVariableDecl, LocalId, ParamId, TypeId,
    };

    fn sp() -> Span {
        Span::dummy()
    }

    fn box_ty() -> HirType {
        HirType::HeapOwned(Box::new(HirType::User(TypeId::new(1))))
    }

    /// `let l<id> = <init>;` binding a mutable owned local.
    fn let_decl(id: u32, init: HirExpr) -> HirStmt {
        HirStmt::new(
            HirStmtKind::VariableDecl(HirVariableDecl {
                local: LocalId::new(id),
                name: format!("l{id}"),
                ty: box_ty(),
                init: Some(init),
                mutability: Mutability::Mutable,
            }),
            sp(),
        )
    }

    /// `l<id> = <value>;` reassignment of a local slot.
    fn reassign(id: u32, value: HirExpr) -> HirStmt {
        HirStmt::new(
            HirStmtKind::Expression(HirExpr::new(
                HirNodeId::new(0),
                sp(),
                box_ty(),
                HirExprKind::Assign(HirAssignExpr {
                    target: HirLValue::Local(LocalId::new(id)),
                    value: Box::new(value),
                }),
            )),
            sp(),
        )
    }

    /// `return l<id>;`
    fn return_local(id: u32) -> HirStmt {
        HirStmt::new(
            HirStmtKind::Return(Some(HirExpr::new(
                HirNodeId::new(0),
                sp(),
                box_ty(),
                HirExprKind::Local(LocalId::new(id)),
            ))),
            sp(),
        )
    }

    /// `new Box()` as a `HeapAlloc` expression — a fresh owned object.
    fn heap_alloc() -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            sp(),
            box_ty(),
            HirExprKind::HeapAlloc(HirAllocation {
                ctor: Default::default(),
                ty: TypeId::new(1),
                args: vec![],
                strategy: Default::default(),
                unwind: Default::default(),
            }),
        )
    }

    /// `self` / a parameter read — an alias, never fresh.
    fn param_read() -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            sp(),
            box_ty(),
            HirExprKind::Param(ParamId::new(0)),
        )
    }

    fn owned_fn(stmts: Vec<HirStmt>) -> HirFunction {
        HirFunction {
            id: FunctionId::new(0),
            name: "make".into(),
            kind: HirFunctionKind::Free,
            return_type: box_ty(),
            body: HirBlock::new(stmts, sp()),
            span: sp(),
            ..Default::default()
        }
    }

    /// `return new Box();` — the sole return yields a fresh allocation, so
    /// the function is "returns only fresh owned".
    #[test]
    fn test_returns_fresh_return_new_is_fresh() {
        let f = owned_fn(vec![HirStmt::new(
            HirStmtKind::Return(Some(heap_alloc())),
            sp(),
        )]);
        assert!(returns_only_fresh_owned(&f));
    }

    /// `return p;` — returning an aliased parameter is NOT fresh; freeing
    /// the binding at scope exit would double-free.
    #[test]
    fn test_returns_fresh_return_alias_is_not_fresh() {
        let f = owned_fn(vec![HirStmt::new(
            HirStmtKind::Return(Some(param_read())),
            sp(),
        )]);
        assert!(!returns_only_fresh_owned(&f));
    }

    /// A mixed function — one path returns a fresh `new`, another returns
    /// an alias — is NOT uniformly fresh: a single non-fresh return path
    /// poisons the verdict.
    #[test]
    fn test_returns_fresh_mixed_return_is_not_fresh() {
        let f = owned_fn(vec![
            HirStmt::new(HirStmtKind::Return(Some(heap_alloc())), sp()),
            HirStmt::new(HirStmtKind::Return(Some(param_read())), sp()),
        ]);
        assert!(!returns_only_fresh_owned(&f));
    }

    /// A function with no return at all (a body-less `extern "C"` declaration) is NOT
    /// fresh — there is nothing proven freshly allocated.
    #[test]
    fn test_returns_fresh_no_return_is_not_fresh() {
        let f = owned_fn(vec![]);
        assert!(!returns_only_fresh_owned(&f));
    }

    /// `let m = new Box(); return m;` — the returned local's origin is a
    /// fresh `HeapAlloc` and it is never reassigned, so the function is
    /// "returns only fresh owned". This is the positive control for the
    /// reassignment guard below.
    #[test]
    fn test_returns_fresh_return_unreassigned_local_is_fresh() {
        let f = owned_fn(vec![let_decl(0, heap_alloc()), return_local(0)]);
        assert!(returns_only_fresh_owned(&f));
    }

    /// `let m = new Box(); m = p; return m;` — the returned local was
    /// reassigned from a parameter alias after its fresh `let`-init, so its
    /// origin no longer proves freshness. Trusting the stale origin would
    /// stamp the function fresh and let drop-insertion double-free the
    /// caller's binding; the reassignment guard must classify it NOT fresh.
    #[test]
    fn test_returns_fresh_return_reassigned_local_is_not_fresh() {
        let f = owned_fn(vec![
            let_decl(0, heap_alloc()),
            reassign(0, param_read()),
            return_local(0),
        ]);
        assert!(!returns_only_fresh_owned(&f));
    }

    /// A non-owned return type is never "fresh owned" regardless of body.
    #[test]
    fn test_returns_fresh_non_owned_return_type_is_not_fresh() {
        let mut f = owned_fn(vec![HirStmt::new(
            HirStmtKind::Return(Some(heap_alloc())),
            sp(),
        )]);
        f.return_type = HirType::I32;
        assert!(!returns_only_fresh_owned(&f));
    }
}

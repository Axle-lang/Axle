//! Pre-scan collectors for the definite-assignment rule.
//!
//! These read-only `HirVisit` walks run once over a function body before
//! the forward dataflow ([`super`]) starts. They answer the two whole-body
//! questions the in-order dataflow cannot: which bare locals are eligible
//! to be tracked, and which locals receive an assignment *somewhere* (the
//! baseline a deferred body is checked against). None of them emit a
//! diagnostic — they only build the sets the dataflow consumes.

use std::collections::HashSet;

use axle_hir_core::ids::LocalId;
use axle_hir_core::ty::HirType;

use axle_hir::expr::{HirExpr, HirExprKind, HirLValue};
use axle_hir::program::{HirFunction, HirProgram};
use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind};
use axle_hir::visitor;
use axle_hir::visitor::{walk_hir_expr, HirVisit};

/// The locals eligible for the rule: declared without an initialiser
/// AND never address-taken in the body. An address-taken local is
/// excluded because codegen always materialises a slot for it (no ICE
/// to guard) and a flow-only read could misjudge an assignment that
/// happened through the escaped pointer.
pub(super) fn collect_tracked(f: &HirFunction, program: &HirProgram) -> HashSet<LocalId> {
    let mut uninit = HashSet::new();
    collect_uninit_decls(&f.body, program, &mut uninit);
    if uninit.is_empty() {
        return uninit;
    }
    let mut addr_taken = AddrTakenScan {
        found: HashSet::new(),
    };
    addr_taken.visit_block(&f.body);
    uninit
        .into_iter()
        .filter(|id| !addr_taken.found.contains(id))
        .collect()
}

/// Every local that receives an assignment *anywhere* in the function —
/// the baseline a deferred body is checked against (see
/// [`AssignedAnywhereScan`]).
pub(super) fn collect_assigned_anywhere(f: &HirFunction) -> HashSet<LocalId> {
    let mut scan = AssignedAnywhereScan {
        found: HashSet::new(),
    };
    scan.visit_block(&f.body);
    scan.found
}

/// Walk the body collecting every `let x : T;` whose declaration has
/// no initialiser and whose type is read whole ([`is_read_whole`]).
///
/// Each `let` mints a fresh `LocalId`, so an id is declared once.
fn collect_uninit_decls(block: &HirBlock, program: &HirProgram, out: &mut HashSet<LocalId>) {
    let mut scan = UninitDeclScan { program, out };
    scan.visit_block(block);
}

/// Whether a value of `ty` is given by one store: a scalar, a pointer, the buffer of a
/// `T[]`, a function, a task, an enum.
///
/// A struct, a tuple or a fixed array is storage of its own, which a program may fill
/// part by part, so it is not tracked. Nor are `Unit`, which holds no value, and `Error`,
/// already diagnosed.
fn is_read_whole(ty: &HirType, program: &HirProgram) -> bool {
    match ty {
        HirType::Unit | HirType::Error => false,
        HirType::Function(_) | HirType::Future(_) => true,
        HirType::User(id) => program.is_enum_type(*id),
        _ => ty.fits_in_ssa_value() || ty.is_dynamic_array(),
    }
}

struct UninitDeclScan<'a> {
    program: &'a HirProgram,
    out: &'a mut HashSet<LocalId>,
}

impl<'a> HirVisit for UninitDeclScan<'a> {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        if let HirStmtKind::VariableDecl(v) = &stmt.kind {
            if v.init.is_none() && is_read_whole(&v.ty, self.program) {
                self.out.insert(v.local);
            }
        }
        visitor::walk_hir_stmt(self, stmt);
    }
}

/// Scans for `&local` operators so an address-taken local is dropped
/// from tracking. Rides the default exhaustive `HirVisit` walk.
struct AddrTakenScan {
    found: HashSet<LocalId>,
}

impl HirVisit for AddrTakenScan {
    fn visit_expr(&mut self, expr: &HirExpr) {
        if let HirExprKind::AddrOf(inner) = &expr.kind {
            if let HirExprKind::Local(id) = &inner.kind {
                self.found.insert(*id);
            }
        }
        walk_hir_expr(self, expr);
    }
}

/// Collects every local that receives an assignment *anywhere* in the
/// body — a bare `x = …`, a compound `x += …`, an `x++`, or a
/// `let x = …` initialiser. A deferred body runs at scope exit, after
/// the rest of the scope has executed, so a local assigned later in the
/// scope is live when the defer reads it. Checking a defer read against
/// this whole-function set (rather than the in-order state at the defer's
/// position) avoids a false positive on that ordering while still catching
/// a read of a local never assigned on any path. Over-inclusion here only
/// ever suppresses a diagnostic (the safe direction for this rule).
struct AssignedAnywhereScan {
    found: HashSet<LocalId>,
}

impl AssignedAnywhereScan {
    fn note_target(&mut self, target: &HirLValue) {
        if let HirLValue::Local(id) = target {
            self.found.insert(*id);
        }
    }
}

impl HirVisit for AssignedAnywhereScan {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        if let HirStmtKind::VariableDecl(v) = &stmt.kind {
            if v.init.is_some() {
                self.found.insert(v.local);
            }
        }
        visitor::walk_hir_stmt(self, stmt);
    }

    fn visit_expr(&mut self, expr: &HirExpr) {
        match &expr.kind {
            HirExprKind::Assign(a) => self.note_target(&a.target),
            HirExprKind::Compound(c) => self.note_target(&c.target),
            HirExprKind::IncDec(d) => self.note_target(&d.target),
            _ => {}
        }
        walk_hir_expr(self, expr);
    }
}

#[cfg(test)]
mod tests {
    use axle_common::Mutability;
    use axle_diagnostics::Span;
    use axle_hir_core::ids::{FunctionId, HirNodeId, LocalId};
    use axle_hir_core::ty::{ArraySize, HirType};

    use axle_hir::expr::HirAssignExpr;
    use axle_hir::program::HirFunction;
    use axle_hir::stmt::{HirBlock, HirVariableDecl};

    use super::*;

    fn sp() -> Span {
        Span::dummy()
    }

    fn int_lit(v: i128) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            sp(),
            HirType::I32,
            HirExprKind::IntLiteral(v),
        )
    }

    fn uninit_decl(ty: HirType, id: u32) -> HirStmt {
        HirStmt::new(
            HirStmtKind::VariableDecl(HirVariableDecl {
                local: LocalId::new(id),
                name: format!("v{id}"),
                ty,
                init: None,
                mutability: Mutability::Mutable,
            }),
            sp(),
        )
    }

    fn fun(stmts: Vec<HirStmt>) -> HirFunction {
        HirFunction {
            id: FunctionId::new(0),
            name: "f".into(),
            params: vec![],
            return_type: HirType::Unit,
            body: HirBlock::new(stmts, sp()),
            span: sp(),
            ..Default::default()
        }
    }

    /// A scalar local declared without an initialiser is tracked — the
    /// exact shape the E0010 dataflow guards.
    #[test]
    fn test_collect_tracked_scalar_uninit_is_tracked() {
        let f = fun(vec![uninit_decl(HirType::I32, 0)]);
        let tracked = collect_tracked(&f, &HirProgram::default());
        assert_eq!(tracked, [LocalId::new(0)].into_iter().collect());
    }

    /// A local declared *with* an initialiser is never tracked — sema
    /// only needs to guard the read-before-any-assignment case.
    #[test]
    fn test_collect_tracked_initialised_decl_is_untracked() {
        let decl = HirStmt::new(
            HirStmtKind::VariableDecl(HirVariableDecl {
                local: LocalId::new(0),
                name: "v0".into(),
                ty: HirType::I32,
                init: Some(int_lit(0)),
                mutability: Mutability::Mutable,
            }),
            sp(),
        );
        let f = fun(vec![decl]);
        assert!(collect_tracked(&f, &HirProgram::default()).is_empty());
    }

    /// A fixed array is storage from its declaration on: a program may fill it slot by
    /// slot, so no single store defines it.
    #[test]
    fn test_collect_tracked_aggregate_type_is_untracked() {
        let array_ty = HirType::Array {
            elem: Box::new(HirType::I32),
            size: ArraySize::Static(4),
        };
        let f = fun(vec![uninit_decl(array_ty, 0)]);
        assert!(
            collect_tracked(&f, &HirProgram::default()).is_empty(),
            "an aggregate slot must never be tracked by the definite-assignment rule"
        );
    }

    /// A local whose address is taken (`&x`) anywhere in the body drops
    /// out of tracking — codegen always materialises a real slot for it,
    /// and a flow-only read could misjudge an assignment reached through
    /// the escaped pointer.
    #[test]
    fn test_collect_tracked_address_taken_local_is_untracked() {
        let read = HirExpr::new(
            HirNodeId::new(0),
            sp(),
            HirType::I32,
            HirExprKind::Local(LocalId::new(0)),
        );
        let addr = HirExpr::new(
            HirNodeId::new(0),
            sp(),
            HirType::Ptr(Some(Box::new(HirType::I32))),
            HirExprKind::AddrOf(Box::new(read)),
        );
        let stmt = HirStmt::new(HirStmtKind::Expression(addr), sp());
        let f = fun(vec![uninit_decl(HirType::I32, 0), stmt]);
        assert!(
            collect_tracked(&f, &HirProgram::default()).is_empty(),
            "an address-taken local must be excluded from tracking"
        );
    }

    /// `collect_assigned_anywhere` sees a plain `x = …` assignment
    /// anywhere in the body, independent of control-flow position — the
    /// baseline a `defer` body is checked against.
    #[test]
    fn test_collect_assigned_anywhere_finds_bare_assign() {
        let assign = HirExpr::new(
            HirNodeId::new(0),
            sp(),
            HirType::I32,
            HirExprKind::Assign(HirAssignExpr {
                target: HirLValue::Local(LocalId::new(0)),
                value: Box::new(int_lit(1)),
            }),
        );
        let stmt = HirStmt::new(HirStmtKind::Expression(assign), sp());
        let f = fun(vec![uninit_decl(HirType::I32, 0), stmt]);
        let anywhere = collect_assigned_anywhere(&f);
        assert!(anywhere.contains(&LocalId::new(0)));
    }

    /// A local that is only ever read, never assigned, is absent from
    /// `collect_assigned_anywhere` — the negative case of the same
    /// predicate.
    #[test]
    fn test_collect_assigned_anywhere_excludes_never_assigned() {
        let read = HirExpr::new(
            HirNodeId::new(0),
            sp(),
            HirType::I32,
            HirExprKind::Local(LocalId::new(0)),
        );
        let stmt = HirStmt::new(HirStmtKind::Expression(read), sp());
        let f = fun(vec![uninit_decl(HirType::I32, 0), stmt]);
        let anywhere = collect_assigned_anywhere(&f);
        assert!(!anywhere.contains(&LocalId::new(0)));
    }
}

//! Pre-scan collectors for the definite-assignment rule.
//!
//! These read-only `HirVisit` walks run once over a function body before
//! the forward dataflow ([`super`]) starts. They answer the two whole-body
//! questions the in-order dataflow cannot: which bare locals are eligible
//! to be tracked, and which locals receive an assignment *somewhere* (the
//! baseline a deferred body is checked against). None of them emit a
//! diagnostic — they only build the sets the dataflow consumes.

use axle_hir::visitor::{walk_hir_expr, HirVisit};
use axle_hir::LocalId;
use axle_hir::{HirBlock, HirExpr, HirExprKind, HirFunction, HirLValue, HirStmt, HirStmtKind};
use std::collections::HashSet;

/// The locals eligible for the rule: declared without an initialiser
/// AND never address-taken in the body. An address-taken local is
/// excluded because codegen always materialises a slot for it (no ICE
/// to guard) and a flow-only read could misjudge an assignment that
/// happened through the escaped pointer.
pub(super) fn collect_tracked(f: &HirFunction) -> HashSet<LocalId> {
    let mut uninit = HashSet::new();
    collect_uninit_decls(&f.body, &mut uninit);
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
/// no initialiser AND whose type fits in an SSA value (the `Direct`
/// candidates — the only shape codegen ICEs on without an init). An
/// aggregate slot declared bare is a buffer on the alloca path, not a
/// tracked binding. A re-declaration with an initialiser of the same
/// id can't happen — each `let` mints a fresh `LocalId` — so a plain
/// insert is sound.
fn collect_uninit_decls(block: &HirBlock, out: &mut HashSet<LocalId>) {
    let mut scan = UninitDeclScan { out };
    scan.visit_block(block);
}

/// A bare declaration is trackable when its type is an SSA-fitting
/// scalar / pointer that `slot_class` could downgrade to `Direct`.
/// `Unit` and `Error` are excluded: a `Unit` slot carries no value to
/// read uninitialised, and an `Error`-typed sub-tree was already
/// diagnosed upstream — flagging a read of it would only cascade.
fn is_trackable_ty(ty: &axle_hir::HirType) -> bool {
    !matches!(ty, axle_hir::HirType::Unit | axle_hir::HirType::Error) && ty.fits_in_ssa_value()
}

struct UninitDeclScan<'a> {
    out: &'a mut HashSet<LocalId>,
}

impl<'a> HirVisit for UninitDeclScan<'a> {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        if let HirStmtKind::VariableDecl(v) = &stmt.kind {
            if v.init.is_none() && is_trackable_ty(&v.ty) {
                self.out.insert(v.local);
            }
        }
        axle_hir::visitor::walk_hir_stmt(self, stmt);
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
        axle_hir::visitor::walk_hir_stmt(self, stmt);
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

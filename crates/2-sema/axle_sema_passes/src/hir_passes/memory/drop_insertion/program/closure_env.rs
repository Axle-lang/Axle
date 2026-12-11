//! What a caller owes for a closure environment handed back to it.
//!
//! # Pipeline role
//!
//! A function whose every return path yields a freshly-allocated
//! **heap-environment** closure makes its caller that environment's sole
//! owner. This module answers that question per function and, when the answer
//! is yes, describes the teardown: the env-struct field types codegen needs to
//! GEP, and the co-owned `Shared<T>` captures the free must release first.
//! [`driver`] computes the table once and `walk::walker::Walker` reads it when a
//! `let g = make(...)` binding registers its scope-exit cleanup.
//!
//! # Entry / exit invariants
//!
//! Entry: escape analysis has stamped each closure's `env_tier` and each
//! capture's `refcount_on_capture` — both are read here, never re-derived.
//! Exit: a `Some` layout means one release, filed at one site, covers every
//! path; a `None` means no teardown is registered at all, which leaks the
//! environment and never double-frees it.

use axle_hir_core::ty::HirType;

use axle_hir::expr::{EnvTier, HirClosure, HirExpr, HirExprKind, OwnedEnvField};
use axle_hir::program::HirProgram;
use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind};
use axle_hir::visitor;
use axle_hir::visitor::HirVisit;

/// The environment-teardown layout a caller's `DropClosureEnv` needs: the
/// full env-struct field types (so codegen builds the struct type to GEP)
/// and the co-owned `Shared<T>` fields to `RefcountDec` before freeing the
/// buffer. A scalar-only environment carries both empty — the free needs
/// no layout.
#[derive(Debug, Clone, Default, PartialEq)]
pub(in super::super) struct ClosureEnvDrop {
    pub(in super::super) field_tys: Vec<HirType>,
    pub(in super::super) owned_fields: Vec<OwnedEnvField>,
}

/// Per-function `returns_owned_closure[fid.0]`: `Some(drop)` when the
/// function provably hands its caller a freshly-allocated **heap-environment**
/// closure on a return / tail path. A caller binding the result
/// (`let g = make(...)`) is then the sole owner of that environment and
/// frees it once at scope exit via [`HirStmtKind::DropClosureEnv`], releasing
/// each co-owned `Shared<T>` field named in `drop` first.
///
/// Detected structurally: a `Closure` node with `env_tier == Heap`
/// appearing directly as a `Return` value or the body's tail result
/// (peeling nothing — a returned alias / local is deliberately excluded,
/// mirroring `returns_fresh` for owned objects, so this never double-frees
/// a value another owner already frees). `env_tier` and each capture's
/// `refcount_on_capture` are stamped by escape analysis, which runs before
/// drop-insertion.
///
/// When a function returns heap-env closures on several paths, the caller's
/// single `DropClosureEnv` cannot tell which env-field layout is live at
/// runtime. A scalar-only free needs no layout, so divergent scalar shapes
/// stay `Some` (empty layout). But divergent shapes that carry co-owned
/// `Shared<T>` fields cannot be released soundly from one site, so the
/// function is conservatively left `None` — the caller registers no
/// teardown and the environment leaks (memory-safe), never double-frees.
pub(super) fn compute_returns_owned_closure(program: &HirProgram) -> Vec<Option<ClosureEnvDrop>> {
    program
        .functions
        .iter()
        .map(|f| {
            let mut w = ClosureReturnWalk {
                returned: Vec::new(),
            };
            w.visit_block(&f.body);
            reconcile_returned_closures(w.returned)
        })
        .collect()
}

/// Collapse the heap-env closures a function returns into one teardown
/// layout, or `None` when none escape / the owning shapes diverge.
fn reconcile_returned_closures(returned: Vec<ClosureEnvDrop>) -> Option<ClosureEnvDrop> {
    let mut iter = returned.into_iter();
    let first = iter.next()?;
    let any_owned = |d: &ClosureEnvDrop| !d.owned_fields.is_empty();
    // A scalar-only free needs no layout, so an environment with no co-owned
    // field is released the same way regardless of its field types.
    if !any_owned(&first) && iter.clone().all(|d| !any_owned(&d)) {
        return Some(ClosureEnvDrop::default());
    }
    // At least one path co-owns a `Shared<T>`: every returned closure must
    // agree on the exact teardown, or the single caller site cannot release
    // the right fields soundly.
    if iter.all(|d| d == first) {
        Some(first)
    } else {
        None
    }
}

struct ClosureReturnWalk {
    returned: Vec<ClosureEnvDrop>,
}

impl HirVisit for ClosureReturnWalk {
    fn visit_block(&mut self, block: &HirBlock) {
        if let Some(tail) = &block.result {
            self.note(tail);
        }
        visitor::walk_hir_block(self, block);
    }

    fn visit_stmt(&mut self, stmt: &HirStmt) {
        if let HirStmtKind::Return(Some(e)) = &stmt.kind {
            self.note(e);
        }
        visitor::walk_hir_stmt(self, stmt);
    }
}

impl ClosureReturnWalk {
    fn note(&mut self, e: &HirExpr) {
        if let HirExprKind::Closure(c) = &e.kind {
            if matches!(c.env_tier, EnvTier::Heap) {
                self.returned.push(closure_env_drop(c));
            }
        }
    }
}

/// Build the teardown layout of one heap-env closure: its ordered field
/// types plus the co-owned `Shared<T>` fields (`refcount_on_capture`) that
/// the env teardown must `RefcountDec`. Ownership and null guard are read off
/// the capture's stamps, never re-derived from the field type.
pub(super) fn closure_env_drop(c: &HirClosure) -> ClosureEnvDrop {
    let field_tys = c.captures.iter().map(|cap| cap.ty.clone()).collect();
    let owned_fields = c
        .captures
        .iter()
        .enumerate()
        .filter(|(_, cap)| cap.refcount_on_capture)
        .map(|(i, cap)| OwnedEnvField {
            index: i as u32,
            class_id: cap.ty.peel_class_id(),
            nullability: cap.nullability,
        })
        .collect();
    ClosureEnvDrop {
        field_tys,
        owned_fields,
    }
}

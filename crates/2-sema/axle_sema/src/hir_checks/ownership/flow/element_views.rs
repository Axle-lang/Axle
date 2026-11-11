//! The loop variables that are a view of an element a container owns.
//!
//! A class iterated through slots (`nextSlot` / `elementAt`) is lowered to a
//! `while` loop whose first statement reads the next slot off the container
//! (`let $for_slot = container.nextSlot(…)`). The statements that follow bind
//! the loop variable by a call on the same container (`let k =
//! container.elementAt($for_slot)`): `k` is a view of the slot's element, not a
//! copy. A call that may write the container (`remove`, `set`, `clear`, …) can
//! release that element, so the view is dead from that call on.
//!
//! Only a container held in a plain local or parameter is tracked; one reached
//! through a field chain is left alone, which errs toward a missed diagnostic
//! and never a refused program.
//!
//! Entry: a function body. Exit: for each tracked container, the loop variables
//! that view it.

use std::collections::{HashMap, HashSet};

use axle_hir::visitor::{walk_hir_stmt, HirVisit};
use axle_hir::{naming, HirBlock, HirExpr, HirExprKind, HirStmt, HirStmtKind, HirType};
use axle_hir_facts::place::alias::peel_transparent;

use super::state::BindingKey;

/// Container binding → the locals that view one of its elements.
#[derive(Default)]
pub(super) struct ElementViews {
    views_of: HashMap<BindingKey, Vec<u32>>,
    viewing: HashSet<u32>,
}

impl ElementViews {
    /// Read every slot loop of `body`.
    pub(super) fn collect(body: &HirBlock) -> Self {
        let mut scan = Self::default();
        scan.visit_block(body);
        scan
    }

    /// The locals that view an element of `container`.
    pub(super) fn views_of(&self, container: BindingKey) -> &[u32] {
        self.views_of.get(&container).map_or(&[], Vec::as_slice)
    }

    /// Whether `local` is a view of a container's element.
    pub(super) fn is_view(&self, local: u32) -> bool {
        self.viewing.contains(&local)
    }

    fn record_loop(&mut self, body: &HirBlock) {
        let Some((slot_stmt, rest)) = body.stmts.split_first() else {
            return;
        };
        let Some(container) = slot_read_container(slot_stmt) else {
            return;
        };
        for stmt in rest {
            let HirStmtKind::VariableDecl(decl) = &stmt.kind else {
                continue;
            };
            let Some(init) = &decl.init else {
                continue;
            };
            if call_receiver(init) == Some(container) && views_storage(&decl.ty) {
                self.views_of
                    .entry(container)
                    .or_default()
                    .push(decl.local.0);
                self.viewing.insert(decl.local.0);
            }
        }
    }
}

impl HirVisit for ElementViews {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        if let HirStmtKind::While(looped) = &stmt.kind {
            self.record_loop(&looped.body);
        }
        walk_hir_stmt(self, stmt);
    }
}

/// Whether a loop variable of this type can be left naming released storage.
/// A scalar element is copied out of its slot, so it outlives any change to the
/// container; a string, an object or a handle is a pointer into it.
fn views_storage(ty: &HirType) -> bool {
    ty.can_carry_storage() || matches!(ty, HirType::HeapShared(_))
}

/// The container a loop's first statement reads a slot off, when that statement
/// is the compiler-written slot read.
fn slot_read_container(stmt: &HirStmt) -> Option<BindingKey> {
    let HirStmtKind::VariableDecl(decl) = &stmt.kind else {
        return None;
    };
    if decl.name != naming::FOR_SLOT_LOCAL {
        return None;
    }
    call_receiver(decl.init.as_ref()?)
}

/// The plain local or parameter a call's first argument names.
pub(super) fn call_receiver(call: &HirExpr) -> Option<BindingKey> {
    let HirExprKind::Call(call) = &peel_transparent(call).kind else {
        return None;
    };
    plain_binding(call.args.first()?)
}

/// The binding an expression names directly, with no projection.
pub(super) fn plain_binding(expr: &HirExpr) -> Option<BindingKey> {
    match &peel_transparent(expr).kind {
        HirExprKind::Local(id) => Some(BindingKey::Local(id.0)),
        HirExprKind::Param(id) => Some(BindingKey::Param(id.0)),
        _ => None,
    }
}

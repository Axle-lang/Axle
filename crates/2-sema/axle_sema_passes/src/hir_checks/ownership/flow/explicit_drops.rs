//! The bindings a function releases by hand with `drop`.
//!
//! The compiler withdraws the scope-end release of a binding it sees dropped
//! anywhere in the function, on every path: the explicit `drop` is then the
//! only release there is. A binding in this set must therefore be released on
//! **every** path that leaves it, and the flow walk asks this set at each exit
//! to tell a binding that is meant to be dropped from one that is merely
//! alive.
//!
//! Entry: a function body. Exit: the local and parameter bindings named by a
//! `drop` statement, each with the span of its first one.

use std::collections::HashMap;

use axle_diagnostics::Span;

use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind};
use axle_hir::visitor::{walk_hir_stmt, HirVisit};

use super::diagnostics::key_of;
use super::state::BindingKey;

/// Every binding a `drop` statement of the function names.
#[derive(Default)]
pub(super) struct ExplicitDrops {
    first_drop: HashMap<BindingKey, Span>,
}

impl ExplicitDrops {
    /// Read the dropped bindings off `body`.
    pub(super) fn collect(body: &HirBlock) -> Self {
        let mut scan = Self::default();
        scan.visit_block(body);
        scan
    }

    /// The span of the first `drop` of `key`.
    pub(super) fn span_of(&self, key: BindingKey) -> Option<Span> {
        self.first_drop.get(&key).copied()
    }
}

impl HirVisit for ExplicitDrops {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        if let HirStmtKind::Free(target) = &stmt.kind {
            let dropped = target.as_place().and_then(key_of);
            if let Some(key @ (BindingKey::Local(_) | BindingKey::Param(_))) = dropped {
                let earliest = self.first_drop.entry(key).or_insert(stmt.span);
                if stmt.span.start() < earliest.start() {
                    *earliest = stmt.span;
                }
            }
        }
        walk_hir_stmt(self, stmt);
    }
}

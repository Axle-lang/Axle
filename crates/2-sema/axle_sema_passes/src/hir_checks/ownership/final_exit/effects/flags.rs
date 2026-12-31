//! The names a body releases under a drop flag.
//!
//! `if (!moved) { release a; }` runs on the paths that did not give `a` away, and
//! the flag says which. The flow graph does not know the two are tied, so every
//! release of such a name is one the walk cannot place on a path.

use std::collections::HashSet;

use axle_hir_core::ids::LocalId;
use axle_hir_core::verdict::LocalRole;

use axle_hir::program::HirFunction;
use axle_hir::query::Probe;
use axle_hir::stmt::{HirStmt, HirStmtKind};
use axle_hir::visitor::{walk_hir_stmt, HirVisit};

/// The names whose release a flag decides.
pub(super) struct FlaggedNames {
    names: HashSet<LocalId>,
}

impl FlaggedNames {
    pub(super) fn of(function: &HirFunction) -> Self {
        let mut search = FlagSearch {
            flags: function
                .locals
                .iter()
                .filter(|local| is_a_drop_flag(local.role))
                .map(|local| local.id)
                .collect(),
            names: HashSet::new(),
        };
        if !search.flags.is_empty() {
            search.visit_function(function);
        }
        Self {
            names: search.names,
        }
    }

    pub(super) fn contains(&self, name: LocalId) -> bool {
        self.names.contains(&name)
    }
}

/// Whether a local of this role says who releases another.
fn is_a_drop_flag(role: LocalRole) -> bool {
    match role {
        LocalRole::DepartureFlag | LocalRole::DropFlag => true,
        LocalRole::Binding
        | LocalRole::FieldReleaseCopy
        | LocalRole::ArrayWalkIndex
        | LocalRole::WalkedArray
        | LocalRole::TransferredParam
        | LocalRole::LaunchedOwner => false,
    }
}

struct FlagSearch {
    flags: HashSet<LocalId>,
    names: HashSet<LocalId>,
}

impl HirVisit for FlagSearch {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        if let HirStmtKind::If(guarded) = &stmt.kind {
            let reads_a_flag = guarded.condition.any_expr(|node| {
                let flag = node.reads_local();
                Probe::found_when(flag.is_some_and(|local| self.flags.contains(&local)))
            });
            if reads_a_flag {
                let released = guarded.then_block.stmts.iter();
                self.names
                    .extend(released.filter_map(|s| s.kind.released_storage()?.peel_to_local()));
            }
        }
        walk_hir_stmt(self, stmt);
    }
}

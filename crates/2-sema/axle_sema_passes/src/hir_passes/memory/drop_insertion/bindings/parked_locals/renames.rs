//! The names of one block: a body may give a binding a second one.
//!
//! Entry: each `let` or store that does nothing else. Exit: the names joined, so
//! what is true of one is true of all.

use std::collections::HashSet;

use axle_hir_core::ids::LocalId;

use axle_hir::expr::{Binding, HirExpr};
use axle_hir::stmt::{HirStmt, HirStmtKind};

use axle_sema_ownership::reach::Reach;

/// A `let` or a store that only gives a binding a second name.
pub(super) struct Rename {
    pub(super) alias: LocalId,
    pub(super) origin: Binding,
}

impl Rename {
    /// The local `stmt` fills and the value it fills it with, when `stmt` does
    /// nothing else: `let a = b;`, or `a = b;` on a line of its own. A store
    /// written inside an expression also hands its value to whatever reads it, so
    /// it renames nothing.
    pub(super) fn filled_by(stmt: &HirStmt) -> Option<(LocalId, &HirExpr)> {
        match &stmt.kind {
            HirStmtKind::VariableDecl(decl) => Some((decl.local, decl.init.as_ref()?)),
            HirStmtKind::Expression(store) => store.stored_into_local(),
            _ => None,
        }
    }
}

/// Every rename of one body.
#[derive(Default)]
pub(super) struct Renames {
    renames: Vec<Rename>,
}

impl Renames {
    pub(super) fn add(&mut self, rename: Rename) {
        self.renames.push(rename);
    }

    /// Whether `name` is one side of a rename.
    pub(super) fn include(&self, name: Binding) -> bool {
        self.renames
            .iter()
            .any(|rename| rename.origin == name || Binding::Local(rename.alias) == name)
    }

    /// The names of each block, each of them leading to the others.
    pub(super) fn names_of_each_block(&self) -> Reach<Binding> {
        let mut names = Reach::new();
        for rename in &self.renames {
            let alias = Binding::Local(rename.alias);
            names.record(alias, [rename.origin]);
            names.record(rename.origin, [alias]);
        }
        names
    }

    /// Adds to `parked` the other names of what it holds: two names of one block are
    /// parked together.
    pub(super) fn join(&self, parked: &mut HashSet<Binding>) {
        self.names_of_each_block().close(parked);
    }
}

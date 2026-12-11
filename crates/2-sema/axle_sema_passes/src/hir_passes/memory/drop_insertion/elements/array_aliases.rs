//! Second names of a candidate buffer: `let b = a`, `b` never re-bound.
//!
//! The two names reach one buffer until `a` is re-bound, and from then on `b`
//! is the only name of the old one and releases it (`reclaim::alias_handoff`).
//! Either name may be the one whose teardown walks the slots, so the element
//! proof judges them as one group: the second name is a candidate in its own
//! right, its declaration is not an exposure, and a refusal of either refuses
//! both.
//!
//! Entry: the candidate set of one body. Exit: every immutable binding whose
//! initialiser is a bare candidate, mapped to that candidate.

use std::collections::{HashMap, HashSet};

use axle_common::Mutability;
use axle_hir_core::ids::LocalId;

use axle_hir::expr::HirExprKind;
use axle_hir::program::HirFunction;
use axle_hir::stmt::{HirStmt, HirStmtKind};
use axle_hir::visitor::{walk_hir_function, walk_hir_stmt, HirVisit};

/// The second names of one body's candidates.
#[derive(Default)]
pub(in super::super) struct ArrayAliases {
    /// Each second name, keyed to the name it was declared from.
    of: HashMap<LocalId, LocalId>,
}

impl ArrayAliases {
    /// Every `let b = a` in `f` whose `a` is one of `candidates`, or a second
    /// name of one.
    pub(in super::super) fn of(f: &HirFunction, candidates: &HashSet<LocalId>) -> Self {
        let mut collector = Collector {
            candidates,
            aliases: Self::default(),
        };
        walk_hir_function(&mut collector, f);
        collector.aliases
    }

    /// The second names.
    pub(in super::super) fn names(&self) -> impl Iterator<Item = LocalId> + '_ {
        self.of.keys().copied()
    }

    /// `true` when `local` is a second name.
    pub(in super::super) fn is_second_name(&self, local: LocalId) -> bool {
        self.of.contains_key(&local)
    }

    /// `true` when `local` is a second name or a name one was declared from.
    pub(in super::super) fn is_grouped(&self, local: LocalId) -> bool {
        self.of.contains_key(&local) || self.of.values().any(|source| *source == local)
    }

    /// Spread a mark on one name to every name of its group, until nothing
    /// changes: a chain `c = b = a` is a group of three.
    pub(in super::super) fn spread_over_groups(&self, marked: &mut HashSet<LocalId>) {
        loop {
            let before = marked.len();
            for (second, source) in &self.of {
                if marked.contains(second) || marked.contains(source) {
                    marked.insert(*second);
                    marked.insert(*source);
                }
            }
            if marked.len() == before {
                return;
            }
        }
    }
}

struct Collector<'c> {
    candidates: &'c HashSet<LocalId>,
    aliases: ArrayAliases,
}

impl HirVisit for Collector<'_> {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        if let HirStmtKind::VariableDecl(d) = &stmt.kind {
            let source = match d.init.as_ref() {
                Some(init) if init.ty == d.ty => match init.kind {
                    HirExprKind::Local(source) => Some(source),
                    _ => None,
                },
                _ => None,
            };
            let immutable = d.mutability == Mutability::Immutable;
            if let Some(source) = source {
                let known =
                    self.candidates.contains(&source) || self.aliases.is_second_name(source);
                if immutable && known {
                    self.aliases.of.insert(d.local, source);
                }
            }
        }
        walk_hir_stmt(self, stmt);
    }
}

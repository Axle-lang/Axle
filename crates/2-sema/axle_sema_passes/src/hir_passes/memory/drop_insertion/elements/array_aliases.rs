//! The names that may stand for one candidate buffer.
//!
//! ```text
//!  let b = a;            b is a second name of a
//!  let b = c ? a : d;    b is a second name of a or of d
//!  a = d;                a leaves its buffer and joins d's
//! ```
//!
//! Which name releases a buffer is the ledger's answer (`reclaim::store_rebind`,
//! `reclaim::alias_handoff`). Any of them may be the one whose teardown walks the
//! slots, so the element proof judges them as one group: a second name is a
//! candidate in its own right, putting the name on is not an exposure, and a
//! refusal of one refuses all.
//!
//! Entry: the candidate set of one body. Exit: every name such a declaration or
//! store gives, mapped to the arrays it may stand for.

use std::collections::{HashMap, HashSet};

use axle_common::Mutability;
use axle_hir_core::ids::LocalId;

use axle_hir::expr::{HirExpr, HirExprKind, HirLValue};
use axle_hir::program::HirFunction;
use axle_hir::stmt::{HirStmt, HirStmtKind, HirVariableDecl};
use axle_hir::visitor::{walk_hir_function, walk_hir_stmt, HirVisit};

/// The groups of names over one body's candidates.
#[derive(Default)]
pub(in super::super) struct ArrayAliases {
    /// Each name, and the arrays it was given at its declaration or by a store.
    given: HashMap<LocalId, HashSet<LocalId>>,
    /// The names declared from an array, `let b = a`.
    second_names: HashSet<LocalId>,
}

impl ArrayAliases {
    /// The groups `f` puts `candidates` in.
    pub(in super::super) fn of(f: &HirFunction, candidates: &HashSet<LocalId>) -> Self {
        let mut collector = Collector {
            candidates,
            aliases: Self::default(),
        };
        walk_hir_function(&mut collector, f);
        collector.aliases
    }

    /// The names declared from an array.
    pub(in super::super) fn second_names(&self) -> &HashSet<LocalId> {
        &self.second_names
    }

    /// `true` when `local` is a second name.
    pub(in super::super) fn is_second_name(&self, local: LocalId) -> bool {
        self.second_names.contains(&local)
    }

    /// `true` when another name may stand for the buffer of `local`.
    pub(in super::super) fn is_grouped(&self, local: LocalId) -> bool {
        self.given.contains_key(&local) || self.given.values().any(|given| given.contains(&local))
    }

    /// Spread a mark on one name to every name of its group, until nothing
    /// changes: a chain `c = b = a` is a group of three.
    pub(in super::super) fn spread_over_groups(&self, marked: &mut HashSet<LocalId>) {
        loop {
            let before = marked.len();
            for (name, given) in &self.given {
                if marked.contains(name) || !given.is_disjoint(marked) {
                    marked.insert(*name);
                    marked.extend(given);
                }
            }
            if marked.len() == before {
                return;
            }
        }
    }
}

/// The arrays `value` names: a bare local, or a choice between such names.
///
/// `None` when one path yields anything else, a new buffer included: its slots have
/// an owner the group would not speak for.
pub(in super::super) fn arrays_named_by(
    value: &HirExpr,
    is_array: &impl Fn(LocalId) -> bool,
) -> Option<HashSet<LocalId>> {
    match &value.kind {
        HirExprKind::Local(id) if is_array(*id) => Some(HashSet::from([*id])),
        HirExprKind::Ternary(choice) => {
            let mut arrays = arrays_named_by(&choice.then_expr, is_array)?;
            arrays.extend(arrays_named_by(&choice.else_expr, is_array)?);
            Some(arrays)
        }
        _ => None,
    }
}

struct Collector<'c> {
    candidates: &'c HashSet<LocalId>,
    aliases: ArrayAliases,
}

impl Collector<'_> {
    /// The candidates `value` names, by themselves or by a second name.
    fn candidates_named_by(&self, value: &HirExpr) -> Option<HashSet<LocalId>> {
        arrays_named_by(value, &|local| {
            self.candidates.contains(&local) || self.aliases.is_second_name(local)
        })
    }

    /// `let b = a`. A mutable `b` could be given a buffer the group never judged.
    fn note_declaration(&mut self, decl: &HirVariableDecl) {
        let Some(init) = decl.init.as_ref() else {
            return;
        };
        if decl.mutability != Mutability::Immutable || init.ty != decl.ty {
            return;
        }
        if let Some(arrays) = self.candidates_named_by(init) {
            self.aliases.second_names.insert(decl.local);
            self.give(decl.local, arrays);
        }
    }

    /// `a = d`, a statement of its own, `a` a candidate too.
    fn note_store(&mut self, stored: &HirExpr) {
        let HirExprKind::Assign(store) = &stored.kind else {
            return;
        };
        let HirLValue::Local(name) = store.target else {
            return;
        };
        if !self.candidates.contains(&name) {
            return;
        }
        if let Some(arrays) = self.candidates_named_by(&store.value) {
            self.give(name, arrays);
        }
    }

    fn give(&mut self, name: LocalId, arrays: HashSet<LocalId>) {
        self.aliases.given.entry(name).or_default().extend(arrays);
    }
}

impl HirVisit for Collector<'_> {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        if let Some(decl) = stmt.as_variable_decl() {
            self.note_declaration(decl);
        }
        if let HirStmtKind::Expression(value) = &stmt.kind {
            self.note_store(value);
        }
        walk_hir_stmt(self, stmt);
    }
}

#[cfg(test)]
#[path = "array_aliases_tests.rs"]
mod tests;

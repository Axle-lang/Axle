//! Which binding a net-zero `Shared<T>` alias reads through.
//!
//! A binding stamped `refcount_pair_is_net_zero` takes no share and owes no
//! release: it is a second name for an object its source keeps alive. That is
//! what makes it free, and also what hides it from the exit logic. A `return
//! alias.child` reads `alias`, which has nothing to release, while the release
//! that *would* free the object belongs to the source — a name the returned
//! expression never spells. Asked of the expression alone, "does it read a
//! binding about to be released" answers no, and the source's release lands
//! before the projection is evaluated.
//!
//! Recording the relation at the declaration lets the exits widen what an
//! expression reads by what its aliases read through, so the value is computed
//! first and the source released after it.
//!
//! Entry: the body's net-zero stamps and its declarations. Exit: a table from
//! each alias to the locals its initialiser named.

use std::collections::{HashMap, HashSet};

use axle_hir::visitor::{self, HirVisit};
use axle_hir::{collect_local_reads, HirExpr, HirFunction, HirStmt, HirStmtKind, LocalId};
use axle_sema_kernel::dataflow;

use crate::hir_passes::memory::drop_insertion::program::collectors::collect_locals;
use crate::hir_passes::memory::drop_insertion::walk::walker::Walker;

/// `alias → the locals its initialiser read`, for the net-zero aliases only.
#[derive(Debug, Default)]
pub(in super::super) struct NetZeroSources {
    of: HashMap<LocalId, HashSet<LocalId>>,
}

impl NetZeroSources {
    /// The table for `f`'s body, over the bindings `net_zero` names.
    pub(in super::super) fn of_function(f: &HirFunction, net_zero: &HashSet<LocalId>) -> Self {
        let mut declarations = Declarations {
            net_zero,
            of: HashMap::new(),
        };
        visitor::walk_hir_block(&mut declarations, &f.body);
        NetZeroSources {
            of: declarations.of,
        }
    }

    /// Add to `reads` every source reachable from an alias already in it.
    ///
    /// The kernel worklist, for the reason `bindings::borrow_alias::BorrowAliases`
    /// gives: each local is enqueued once, so an alias of an alias drains.
    fn reach(&self, reads: &mut HashSet<LocalId>) {
        let reached = dataflow::propagate(reads.iter().map(|l| l.0), |n| {
            self.of
                .get(&LocalId::new(n))
                .into_iter()
                .flatten()
                .map(|l| l.0)
        });
        reads.extend(reached.into_iter().map(LocalId::new));
    }
}

struct Declarations<'a> {
    net_zero: &'a HashSet<LocalId>,
    of: HashMap<LocalId, HashSet<LocalId>>,
}

impl HirVisit for Declarations<'_> {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        if let HirStmtKind::VariableDecl(decl) = &stmt.kind {
            if let Some(init) = &decl.init {
                if self.net_zero.contains(&decl.local) {
                    self.of.insert(decl.local, collect_local_reads(init));
                }
            }
        }
        visitor::walk_hir_stmt(self, stmt);
    }
}

impl Walker<'_> {
    /// The locals `expr` reads, and the sources of every net-zero alias among
    /// them.
    ///
    /// For the exits: a binding whose release is due at this exit but which the
    /// expression names only through an alias is still read by it.
    pub(in super::super) fn reads_through(&self, expr: &HirExpr) -> HashSet<LocalId> {
        let mut reads = collect_locals(expr);
        self.net_zero_sources.reach(&mut reads);
        reads
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn set(ids: &[u32]) -> HashSet<LocalId> {
        ids.iter().copied().map(LocalId::new).collect()
    }

    fn table(entries: &[(u32, &[u32])]) -> NetZeroSources {
        NetZeroSources {
            of: entries
                .iter()
                .map(|(alias, sources)| (LocalId::new(*alias), set(sources)))
                .collect(),
        }
    }

    #[test]
    fn test_reach_adds_the_source_behind_an_alias() {
        let mut reads = set(&[1]);
        table(&[(1, &[0])]).reach(&mut reads);
        assert_eq!(reads, set(&[0, 1]));
    }

    #[test]
    fn test_reach_follows_an_alias_of_an_alias() {
        let mut reads = set(&[2]);
        table(&[(2, &[1]), (1, &[0])]).reach(&mut reads);
        assert_eq!(reads, set(&[0, 1, 2]));
    }

    #[test]
    fn test_reach_leaves_an_ordinary_local_alone() {
        let mut reads = set(&[5]);
        table(&[(1, &[0])]).reach(&mut reads);
        assert_eq!(reads, set(&[5]));
    }
}

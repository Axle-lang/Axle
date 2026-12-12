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

use std::collections::HashSet;

use axle_hir_core::ids::LocalId;

use axle_hir::expr::HirExpr;
use axle_hir::program::HirFunction;
use axle_hir::stmt::{HirStmt, HirStmtKind};
use axle_hir::visitor;
use axle_hir::visitor::HirVisit;

use axle_sema_ownership::reach::Reach;

use crate::hir_passes::memory::drop_insertion::program::collectors::collect_locals;
use crate::hir_passes::memory::drop_insertion::walk::walker::Walker;

/// `alias → the locals its initialiser read`, for the bindings `net_zero`
/// names in `f`'s body.
pub(in super::super) fn sources_of(f: &HirFunction, net_zero: &HashSet<LocalId>) -> Reach<LocalId> {
    let mut declarations = Declarations {
        net_zero,
        sources: Reach::new(),
    };
    visitor::walk_hir_block(&mut declarations, &f.body);
    declarations.sources
}

struct Declarations<'a> {
    net_zero: &'a HashSet<LocalId>,
    sources: Reach<LocalId>,
}

impl HirVisit for Declarations<'_> {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        if let HirStmtKind::VariableDecl(decl) = &stmt.kind {
            if let Some(init) = &decl.init {
                if self.net_zero.contains(&decl.local) {
                    self.sources.record(decl.local, init.local_reads());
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
        self.net_zero_sources.close(&mut reads);
        reads
    }
}

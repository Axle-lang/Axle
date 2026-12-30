//! **E0513**, through a `*`: the object of a `Shared<T>` handle, kept by something
//! other than a handle.
//!
//! ```text
//!  read(*p);            lent for the call
//!  (*p).n               lent for the read
//!
//!  let b = *p;          refused: `b` would name the object without counting it
//!  h.one = *p;          refused: `h` would release what the handles release
//!  return *p;           refused, and so are `own *p`, `throw *p`, `(*p, 1)`
//! ```
//!
//! A view hides the count: the object lives as long as the handles do, whatever else
//! names it. The handle itself is the value to keep. It reads the object the same way,
//! and each place that stores one takes a count of its own.
//!
//! A launch is given the handle in place of the view where the two are the same address
//! (`HirSpawn::pack_shared_handles`). A view still there is one the task would hold with
//! no count.
//!
//! Entry: the author's bodies, before any inliner. Exit: no view is bound, stored,
//! returned, thrown, given away or left to a task.

use axle_hir::expr::{HirExpr, HirExprKind};
use axle_hir::program::HirFunction;
use axle_hir::stmt::{HirStmt, HirStmtKind};
use axle_hir::visitor::{walk_hir_expr, walk_hir_stmt, HirVisit};

use axle_sema_facts::ownership::retention::OwnershipFacts;

use crate::error::SemanticError;

/// Refuse every view of a shared object that `f` keeps.
pub(crate) fn check_function(
    facts: &OwnershipFacts,
    f: &HirFunction,
    errors: &mut Vec<SemanticError>,
) {
    let mut check = SharedView { facts, errors };
    f.for_each_return_value(|value| check.refuse_kept(value, Kept::Returned));
    check.visit_block(&f.body);
}

/// What would hold the view past the expression that made it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kept {
    Bound,
    Stored,
    InsideAValue,
    Returned,
    Thrown,
    GivenAway,
    LeftToATask,
}

impl Kept {
    /// How the diagnostic says it, after "and it is".
    fn wording(self) -> &'static str {
        match self {
            Kept::Bound => "given another name",
            Kept::Stored => "stored",
            Kept::InsideAValue => "put inside another value",
            Kept::Returned => "returned",
            Kept::Thrown => "thrown",
            Kept::GivenAway => "given to a new owner",
            Kept::LeftToATask => "handed to a task",
        }
    }
}

struct SharedView<'a> {
    facts: &'a OwnershipFacts,
    errors: &'a mut Vec<SemanticError>,
}

impl SharedView<'_> {
    /// Refuse each view `value` may be, on any of its branches. What a literal is made
    /// of is judged where the walk meets the literal.
    fn refuse_kept(&mut self, value: &HirExpr, kept: Kept) {
        if value.shared_view_handle().is_some() {
            let refusal = SemanticError::shared_object_kept(kept.wording(), value.span);
            self.errors.push(refusal);
            return;
        }
        let value = value.peel_casts();
        if Self::parts_of_literal(value).is_some() {
            return;
        }
        for branch in value.value_children().unwrap_or_default() {
            self.refuse_kept(branch, kept);
        }
    }

    /// What `literal` puts in the value it makes, `None` when it is no literal.
    fn parts_of_literal(literal: &HirExpr) -> Option<Vec<&HirExpr>> {
        match literal.as_array_literal() {
            Some(elements) => Some(elements.iter().collect()),
            None => literal.aggregate_literal_parts(),
        }
    }
}

impl HirVisit for SharedView<'_> {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        if let HirStmtKind::VariableDecl(decl) = &stmt.kind {
            if let Some(init) = &decl.init {
                self.refuse_kept(init, Kept::Bound);
            }
        }
        if let HirStmtKind::Throw(thrown) = &stmt.kind {
            self.refuse_kept(&thrown.value, Kept::Thrown);
        }
        if let HirStmtKind::SuperCall(call) = &stmt.kind {
            for given in self.facts.values_given_by_super(call) {
                self.refuse_kept(given, Kept::GivenAway);
            }
        }
        walk_hir_stmt(self, stmt);
    }

    fn visit_expr(&mut self, expr: &HirExpr) {
        for part in Self::parts_of_literal(expr).unwrap_or_default() {
            self.refuse_kept(part, Kept::InsideAValue);
        }
        // A store over a name gives nothing away, and keeps the view all the same.
        if let HirExprKind::Assign(store) = &expr.kind {
            self.refuse_kept(&store.value, Kept::Stored);
        } else {
            for given in self.facts.values_given_by(expr) {
                self.refuse_kept(given, Kept::GivenAway);
            }
        }
        if let HirExprKind::Spawn(launch) = &expr.kind {
            for argument in launch.launch_args() {
                self.refuse_kept(argument, Kept::LeftToATask);
            }
        }
        walk_hir_expr(self, expr);
    }
}

#[cfg(test)]
mod tests;

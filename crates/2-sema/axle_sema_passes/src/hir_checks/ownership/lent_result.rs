//! **E0513**, behind a call: what a function hands back of an object its caller only
//! borrows, given to a new owner.
//!
//! ```text
//!  fn held(s : Spare) : Card { return s.card; }
//!
//!  fn fill(mut h : Holder, s : Spare) : void {
//!      h.one = s.card;        refused by `borrow_escape`: a field of a borrowed object
//!      h.one = held(s);       refused here: the same object, behind a call
//!  }
//! ```
//!
//! `s` releases its card and `h` would too. The borrowed object is a parameter that is
//! not `own`, or the receiver. The result of a function that made its object belongs to
//! the caller, and may be given to anyone.
//!
//! What a value names of a borrowed object is read from [`BorrowedValues`], and what counts
//! as giving is [`OwnershipFacts::values_given_by`]. A local carries what it is bound to, so
//! `let c = held(s); h.one = c;` is refused at the store.
//!
//! What a slot of a borrowed array holds may be stored elsewhere, as `h.one = s.cards[0]`
//! may. It is refused to a callee and to a constructor, which `eat(own s.cards[0])` is by
//! the ownership flow: `eat(first(s))` releases what the slot still names.
//!
//! A part of the value a store replaces is not refused either: after
//! `let first = self.head;`, `self.head = first.after();` leaves the list one owner.
//!
//! An object that belongs to a **local** is not refused: the function that owns the
//! local keeps the release of what it lent to itself. The object of a `Shared<T>` is, even
//! when the handle is a local: a release that is counted cannot be held back.
//!
//! ```text
//!  let s = share new Spare();
//!  h.one = s.get();               refused: the last handle of `s` releases the card
//!  read(s.get())                  a look
//! ```
//!
//! Entry: the author's bodies, before any inliner. Exit: every such gift is reported.

use axle_hir::expr::{HirExpr, HirExprKind};
use axle_hir::program::HirFunction;
use axle_hir::stmt::{HirStmt, HirStmtKind};
use axle_hir::visitor::HirVisit;

use axle_sema_facts::ownership::retention::lent_results::LentResults;
use axle_sema_facts::ownership::retention::OwnershipFacts;

use super::borrowed_values::{Borrowed, BorrowedValues, NewOwner, StoredIn};
use super::place_aliases::{AliasWalk, PlaceAliases};
use crate::error::SemanticError;

/// Refuse every gift, in `f`, of an object a call handed back out of a borrowed one.
pub(crate) fn check_function(
    facts: &OwnershipFacts,
    lent_results: &LentResults,
    f: &HirFunction,
    errors: &mut Vec<SemanticError>,
) {
    let mut visitor = LentResult {
        values: BorrowedValues::of(f, facts, lent_results),
        errors,
    };
    visitor.visit_block(&f.body);
}

struct LentResult<'a> {
    values: BorrowedValues<'a>,
    errors: &'a mut Vec<SemanticError>,
}

impl LentResult<'_> {
    /// One refusal per value given, naming the first object it belongs to.
    fn refuse_if_lent(&mut self, given: &HirExpr, receiver: &NewOwner) {
        let borrowed = self.values.named_by(given).into_iter();
        let mut lenders = borrowed.filter_map(|borrowed| borrowed.lender_against(receiver));
        if let Some(lender) = lenders.next() {
            let refusal = SemanticError::lent_result_given_away(&lender.owner, given.span);
            self.errors.push(refusal);
        }
    }
}

impl AliasWalk for LentResult<'_> {
    type Place = Borrowed;

    fn aliases(&mut self) -> &mut PlaceAliases<Borrowed> {
        &mut self.values.aliases
    }

    fn diagnostics(&mut self) -> Option<&mut Vec<SemanticError>> {
        Some(&mut *self.errors)
    }
}

impl HirVisit for LentResult<'_> {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        if let HirStmtKind::SuperCall(call) = &stmt.kind {
            for given in self.values.facts.values_given_by_super(call) {
                self.refuse_if_lent(given, &NewOwner::Callee);
            }
        }
        self.walk_tracked_stmt(stmt);
        if let HirStmtKind::VariableDecl(decl) = &stmt.kind {
            self.values.record_declaration(decl);
        }
    }

    /// The operands are walked first: a block among them binds names its value reads.
    fn visit_expr(&mut self, expr: &HirExpr) {
        self.walk_tracked_expr(expr);
        if let HirExprKind::Assign(store) = &expr.kind {
            if self.values.record_store(store) == StoredIn::ThisFrame {
                return;
            }
        }
        let receiver = self.values.new_owner(expr);
        for given in self.values.facts.values_given_by(expr) {
            self.refuse_if_lent(given, &receiver);
        }
    }
}

#[cfg(test)]
mod tests;

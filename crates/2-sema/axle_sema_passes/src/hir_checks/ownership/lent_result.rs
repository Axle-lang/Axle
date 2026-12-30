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
//! Which results are lent is read from [`LentResults`], and what counts as giving is
//! [`OwnershipFacts::values_given_by`]. A local carries what it is bound to
//! ([`PlaceAliases`]), so `let c = held(s); h.one = c;` is refused at the store.
//!
//! What a slot of a borrowed array holds may be stored elsewhere, as `h.one = s.cards[0]`
//! may. It is refused to a callee and to a constructor, which `eat(own s.cards[0])` is by
//! the ownership flow: `eat(first(s))` releases what the slot still names.
//!
//! A part of the value a store replaces is not refused either: after
//! `let first = self.head;`, `self.head = first.after();` leaves the list one owner.
//!
//! An object that belongs to a **local** is not refused: the function that owns the
//! local keeps the release of what it lent to itself.
//!
//! Entry: the author's bodies, before any inliner. Exit: every such gift is reported.

use std::collections::HashSet;

use axle_hir_core::ids::{LocalId, ParamId};

use axle_hir::expr::{Binding, FieldWrite, HirCallExpr, HirExpr, HirExprKind, HirLValue};
use axle_hir::program::HirFunction;
use axle_hir::stmt::{HirStmt, HirStmtKind};
use axle_hir::visitor::HirVisit;

use axle_sema_facts::ownership::retention::lent_results::LentResults;
use axle_sema_facts::ownership::retention::OwnershipFacts;

use self::borrowed::{Borrowed, NewOwner, Place};
use super::place_aliases::{AliasWalk, PlaceAliases};
use crate::error::SemanticError;

mod borrowed;

/// Refuse every gift, in `f`, of an object a call handed back out of a borrowed one.
pub(crate) fn check_function(
    facts: &OwnershipFacts,
    lent_results: &LentResults,
    f: &HirFunction,
    errors: &mut Vec<SemanticError>,
) {
    let mut visitor = LentResult {
        facts,
        lent_results,
        function: f,
        aliases: PlaceAliases::new(),
        arrays_named_twice: HashSet::new(),
        errors,
    };
    visitor.visit_block(&f.body);
}

struct LentResult<'a> {
    facts: &'a OwnershipFacts,
    lent_results: &'a LentResults,
    function: &'a HirFunction,
    /// What each local is bound to.
    aliases: PlaceAliases<Borrowed>,
    /// The arrays two locals name: a store through one name fills the other's slots.
    arrays_named_twice: HashSet<LocalId>,
    errors: &'a mut Vec<SemanticError>,
}

/// A local array, or one of its rows.
struct LocalRow {
    array: LocalId,
    /// How many slots are read to reach the row: none for the array itself.
    depth: usize,
}

impl LentResult<'_> {
    /// Everything `value` may name of a borrowed object. A choice carries what each of its
    /// values names, and a literal what it is made of: in its slots when it is an array.
    fn borrowed_by(&self, value: &HirExpr) -> Vec<Borrowed> {
        let value = value.peel_object_casts();
        if let Some(elements) = value.as_array_literal() {
            return self.lent_to_a_literal(elements);
        }
        if let Some(choices) = value.value_children() {
            let choices = choices.into_iter();
            return choices
                .flat_map(|choice| self.borrowed_by(choice))
                .collect();
        }
        let values = value.values_put_in_place().into_iter();
        values.flat_map(|held| self.named_by(held)).collect()
    }

    fn named_by(&self, value: &HirExpr) -> Vec<Borrowed> {
        let value = value.peel_object_casts();
        if let HirExprKind::Field(read) | HirExprKind::SafeField(read) = &value.kind {
            let holders = self.named_by(&read.receiver).into_iter();
            return holders.map(|holder| holder.field(read.slot())).collect();
        }
        if let HirExprKind::Call(call) = &value.kind {
            return self.lent_by_call(call);
        }
        if let HirExprKind::Index(read) = &value.kind {
            let held = self.borrowed_by(&read.receiver).into_iter();
            return held.map(Borrowed::read_from_a_slot).collect();
        }
        let binding = match matches!(value.kind, HirExprKind::SelfExpr) {
            true => self.function.receiver_param().map(Binding::Param),
            false => Binding::named_by(value),
        };
        match binding {
            Some(Binding::Local(local)) => self.aliases.places(local).to_vec(),
            Some(Binding::Param(param)) => self.borrowed_param(param).into_iter().collect(),
            None => Vec::new(),
        }
    }

    /// `param` as an object the caller still owns, which one declared `own` is not.
    fn borrowed_param(&self, param: ParamId) -> Option<Borrowed> {
        let mut params = self.function.params.iter();
        let declared = params.find(|declared| declared.id == param)?;
        let is_given = declared.ownership.retains_argument();
        (!is_given).then(|| {
            Borrowed::in_place(Place {
                owner: declared.name.clone(),
                fields: Vec::new(),
            })
        })
    }

    fn lent_by_call(&self, call: &HirCallExpr) -> Vec<Borrowed> {
        let lenders = self.lent_results.lenders_of(call, self.facts).into_iter();
        lenders
            .flat_map(|lender| {
                let borrowed = self.borrowed_by(lender.argument).into_iter();
                borrowed.map(move |borrowed| borrowed.handed_back(lender.part))
            })
            .collect()
    }

    /// What an array literal of `elements` holds in its slots.
    fn lent_to_a_literal(&self, elements: &[HirExpr]) -> Vec<Borrowed> {
        let held = elements
            .iter()
            .flat_map(|element| self.borrowed_by(element));
        held.map(|held| held.put_in_slots(1)).collect()
    }

    /// The local `array` is, or is a row of.
    fn local_row(mut array: &HirExpr) -> Option<LocalRow> {
        let mut depth = 0;
        while let HirExprKind::Index(row) = &array.peel_object_casts().kind {
            array = &row.receiver;
            depth += 1;
        }
        let array = array.peel_to_local()?;
        Some(LocalRow { array, depth })
    }

    /// The place whose value `store` replaces, when it is one place of a borrowed object.
    fn place_replaced_by(&self, store: FieldWrite<'_>) -> Option<Place> {
        let holders = self.named_by(store.receiver);
        let [holder] = holders.as_slice() else {
            return None;
        };
        let holder = holder.read_in_place()?;
        Some(holder.clone().field(store.slot()))
    }

    /// The local whose slot `target` is, in one of its rows or not, when its array is this
    /// function's: it carries what its slots are given, and is judged where it goes in turn.
    /// An array literal fills its buffer that way.
    fn array_of_this_frame(&self, target: &HirLValue) -> Option<LocalRow> {
        let HirLValue::Index { receiver, .. } = target else {
            return None;
        };
        let row = Self::local_row(receiver)?;
        let is_alone = !self.arrays_named_twice.contains(&row.array);
        let mut held = self.aliases.places(row.array).iter();
        let is_made_here = held.all(Borrowed::is_held_in_a_slot);
        (is_alone && is_made_here).then_some(row)
    }

    /// Who receives the values `expr` gives away.
    fn new_owner(&self, expr: &HirExpr) -> NewOwner {
        let HirExprKind::Assign(_) = &expr.kind else {
            return NewOwner::Callee;
        };
        let field = expr.field_write();
        let replaced = field.and_then(|field| self.place_replaced_by(field));
        NewOwner::Place { replaced }
    }

    /// One refusal per value given, naming the first object it belongs to.
    fn refuse_if_lent(&mut self, given: &HirExpr, receiver: &NewOwner) {
        let borrowed = self.borrowed_by(given).into_iter();
        let mut lenders = borrowed.filter_map(|borrowed| borrowed.lender_against(receiver));
        if let Some(lender) = lenders.next() {
            let refusal = SemanticError::lent_result_given_away(&lender.owner, given.span);
            self.errors.push(refusal);
        }
    }

    fn note_second_name(&mut self, local: LocalId, value: Option<&HirExpr>) {
        let array = value.filter(|value| value.ty.peel_array().is_some());
        if let Some(first) = array.and_then(Self::local_row) {
            self.arrays_named_twice.extend([first.array, local]);
        }
    }

    fn rebind(&mut self, local: LocalId, value: Option<&HirExpr>) {
        self.note_second_name(local, value);
        let borrowed = value.map(|value| self.borrowed_by(value));
        self.aliases.rebind(local, borrowed.unwrap_or_default());
    }
}

impl AliasWalk for LentResult<'_> {
    type Place = Borrowed;

    fn aliases(&mut self) -> &mut PlaceAliases<Borrowed> {
        &mut self.aliases
    }

    fn diagnostics(&mut self) -> Option<&mut Vec<SemanticError>> {
        Some(&mut *self.errors)
    }
}

impl HirVisit for LentResult<'_> {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        if let HirStmtKind::SuperCall(call) = &stmt.kind {
            for given in self.facts.values_given_by_super(call) {
                self.refuse_if_lent(given, &NewOwner::Callee);
            }
        }
        self.walk_tracked_stmt(stmt);
        if let HirStmtKind::VariableDecl(decl) = &stmt.kind {
            self.rebind(decl.local, decl.init.as_ref());
        }
    }

    /// The operands are walked first: a block among them binds names its value reads.
    fn visit_expr(&mut self, expr: &HirExpr) {
        self.walk_tracked_expr(expr);
        if let HirExprKind::Assign(store) = &expr.kind {
            if let HirLValue::Local(local) = &store.target {
                self.rebind(*local, Some(&store.value));
                return;
            }
            if let Some(row) = self.array_of_this_frame(&store.target) {
                let held = self.borrowed_by(&store.value).into_iter();
                let held = held.map(|held| held.put_in_slots(row.depth + 1)).collect();
                self.aliases.also_holds(row.array, held);
                return;
            }
        }
        let receiver = self.new_owner(expr);
        for given in self.facts.values_given_by(expr) {
            self.refuse_if_lent(given, &receiver);
        }
    }
}

#[cfg(test)]
mod tests;

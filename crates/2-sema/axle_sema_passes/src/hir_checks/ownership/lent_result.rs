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
//! A part of the value a store replaces is not refused either: after
//! `let first = self.head;`, `self.head = first.after();` leaves the list one owner.
//!
//! An object that belongs to a **local** is not refused: the function that owns the
//! local keeps the release of what it lent to itself.
//!
//! Entry: the author's bodies, before any inliner. Exit: every such gift is reported.

use axle_hir_core::ids::{LocalId, ParamId};
use axle_hir_core::verdict::FieldSlot;

use axle_hir::expr::{Binding, FieldWrite, HirCallExpr, HirExpr, HirExprKind, HirLValue};
use axle_hir::program::HirFunction;
use axle_hir::stmt::{HirStmt, HirStmtKind};
use axle_hir::visitor::HirVisit;

use axle_sema_facts::ownership::retention::lent_results::LentResults;
use axle_sema_facts::ownership::retention::OwnershipFacts;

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
        facts,
        lent_results,
        function: f,
        aliases: PlaceAliases::new(),
        errors,
    };
    visitor.visit_block(&f.body);
}

/// A place inside an object this function borrows: the borrowed name, then the fields
/// read on the way.
#[derive(Debug, Clone, PartialEq)]
struct Place {
    owner: String,
    fields: Vec<FieldSlot>,
}

impl Place {
    fn field(mut self, field: FieldSlot) -> Self {
        self.fields.push(field);
        self
    }

    fn is_inside(&self, holder: &Place) -> bool {
        self.owner == holder.owner && self.fields.starts_with(&holder.fields)
    }
}

/// What a value names of the objects this function borrows.
#[derive(Debug, Clone, PartialEq)]
enum Borrowed {
    /// The object at this place, read here.
    InPlace(Place),
    /// Something inside the object at this place, read here: `n` once a loop has run
    /// `n = n.next;`.
    Inside(Place),
    /// Something inside the object at this place, handed back by a call.
    ThroughACall(Place),
}

impl Borrowed {
    /// The value read one `field` further. A field met twice is not spelled again, so a
    /// walk down a list names finitely many places.
    fn field(self, field: FieldSlot) -> Self {
        match self {
            Borrowed::InPlace(place) if place.fields.contains(&field) => Borrowed::Inside(place),
            Borrowed::InPlace(place) => Borrowed::InPlace(place.field(field)),
            Borrowed::Inside(place) => Borrowed::Inside(place),
            Borrowed::ThroughACall(place) => Borrowed::ThroughACall(place),
        }
    }

    /// The place a call handed this back from.
    fn lender(self) -> Option<Place> {
        match self {
            Borrowed::ThroughACall(place) => Some(place),
            Borrowed::InPlace(_) | Borrowed::Inside(_) => None,
        }
    }

    fn handed_back(self) -> Self {
        match self {
            Borrowed::InPlace(place) | Borrowed::Inside(place) | Borrowed::ThroughACall(place) => {
                Borrowed::ThroughACall(place)
            }
        }
    }
}

struct LentResult<'a> {
    facts: &'a OwnershipFacts,
    lent_results: &'a LentResults,
    function: &'a HirFunction,
    /// What each local is bound to.
    aliases: PlaceAliases<Borrowed>,
    errors: &'a mut Vec<SemanticError>,
}

impl LentResult<'_> {
    /// Everything `value` may name of a borrowed object. A literal carries what it is
    /// made of, and a choice what each of its values names.
    fn borrowed_by(&self, value: &HirExpr) -> Vec<Borrowed> {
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
            Borrowed::InPlace(Place {
                owner: declared.name.clone(),
                fields: Vec::new(),
            })
        })
    }

    fn lent_by_call(&self, call: &HirCallExpr) -> Vec<Borrowed> {
        let lenders = self.lent_results.lenders_of(call, self.facts).into_iter();
        lenders
            .flat_map(|lender| self.borrowed_by(lender))
            .map(Borrowed::handed_back)
            .collect()
    }

    /// The place whose value `store` replaces, when it is one place of a borrowed object.
    fn place_replaced_by(&self, store: FieldWrite<'_>) -> Option<Place> {
        let holders = self.named_by(store.receiver);
        let [Borrowed::InPlace(holder)] = holders.as_slice() else {
            return None;
        };
        Some(holder.clone().field(store.slot()))
    }

    /// The local whose slot `target` is, in one of its rows or not, when its array is this
    /// function's: it carries what its slots are given, and is judged where it goes in turn.
    /// An array literal fills its buffer that way.
    fn array_of_this_frame(&self, target: &HirLValue) -> Option<LocalId> {
        let HirLValue::Index { receiver, .. } = target else {
            return None;
        };
        let mut array = receiver;
        while let HirExprKind::Index(row) = &array.peel_object_casts().kind {
            array = &row.receiver;
        }
        let array = array.peel_to_local()?;
        let mut held = self.aliases.places(array).iter();
        let is_borrowed = held.any(|held| !matches!(held, Borrowed::ThroughACall(_)));
        (!is_borrowed).then_some(array)
    }

    /// One refusal per value given, naming the first object it belongs to. A part of the
    /// value a store replaces gains no second owner: `self.head = first.after();`.
    fn refuse_if_lent(&mut self, given: &HirExpr, replaced: Option<&Place>) {
        let is_put_back =
            |lender: &Place| replaced.is_some_and(|replaced| lender.is_inside(replaced));
        let borrowed = self.borrowed_by(given).into_iter();
        let mut lenders = borrowed.filter_map(Borrowed::lender);
        if let Some(lender) = lenders.find(|lender| !is_put_back(lender)) {
            let refusal = SemanticError::lent_result_given_away(&lender.owner, given.span);
            self.errors.push(refusal);
        }
    }

    fn rebind(&mut self, local: LocalId, value: Option<&HirExpr>) {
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
                self.refuse_if_lent(given, None);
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
            if let Some(array) = self.array_of_this_frame(&store.target) {
                let held = self.borrowed_by(&store.value);
                self.aliases.also_holds(array, held);
                return;
            }
        }
        let field = expr.field_write();
        let replaced = field.and_then(|field| self.place_replaced_by(field));
        for given in self.facts.values_given_by(expr) {
            self.refuse_if_lent(given, replaced.as_ref());
        }
    }
}

#[cfg(test)]
mod tests;

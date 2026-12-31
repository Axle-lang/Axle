//! The stores into a local that must not simply release the value they displace, because
//! something still names the inside of it.
//!
//! ```text
//!  let n = p.node;          n is read out of p
//!  p = Pack { … };          releasing what p held frees the object under n
//!  return n.v;              n is read past the store
//! ```
//!
//! | The store runs | It is listed when a name read out of the target |
//! |---|---|
//! | as a statement | may be read after it |
//! | in a statement an expression holds (an arm of `f(match …)`) | is alive at all: the whole expression is one step |
//! | in a loop over something read out of the target | always: the loop holds it, under no name |
//! | anywhere | was given to an owner, which releases it: `h.node = p.node`, `eat(own n)` |
//!
//! A name given the whole value (`let b = a`) is not read out of it: the release ledger
//! already follows such a pair. A pattern reads its value out of what it matches, even one
//! that binds it whole: no pair follows it.
//!
//! A store into a **field** asks a second question. A name that read the old object is
//! offered its release, unless a part of that object was given to an owner:
//!
//! ```text
//!  let first = self.head;
//!  self.head = first.next;     releasing `first` would free what the field now holds
//! ```
//!
//! Entry: one body, before the walk writes a release in it. Exit: the stores, by node, with
//! who holds a part of the old value, and the names that gave a part away. Any doubt lists
//! the store or the name, which costs a leak.

use std::collections::{HashMap, HashSet};

use axle_hir_core::ids::{HirNodeId, LocalId};

use axle_hir::expr::{HirExpr, HirExprKind};
use axle_hir::program::HirFunction;
use axle_hir::stmt::{HirStmt, HirStmtKind};
use axle_hir::visitor::{walk_hir_expr, walk_hir_function, walk_hir_stmt, HirVisit};

use axle_sema_facts::ownership::provenance::Premises;
use axle_sema_ownership::provenance::{MadeShape, StorageProvenance};
use axle_sema_ownership::reach::Reach;

use crate::hir_passes::memory::caller_reach::{BodySteps, Life, NameLives, NamesLedInto, Step};
use crate::hir_passes::memory::drop_insertion::program::callee_returns::CalleeReturns;
use crate::hir_passes::memory::drop_insertion::reclaim::aliasing::aliased_operands;

/// Who holds a part of the value a store displaces.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in super::super) enum PartHolder {
    /// A name reads it, and owes nothing for it: the old value may be released once that
    /// name is dead.
    AName,
    /// Somebody owns it and will release it: the old value must not be.
    AnOwner,
}

/// What a body does with the inside of the values its names hold.
pub(in super::super) struct HeldParts {
    /// The stores into a name that displace a value somebody still holds a part of.
    pub(in super::super) read_past: HashMap<HirNodeId, PartHolder>,
    /// The names something read out of which was given to an owner.
    pub(in super::super) given_out_of: HashSet<LocalId>,
}

/// The parts `function` reads out of its values, and who holds them.
pub(in super::super) fn held_parts(
    function: &HirFunction,
    callees: CalleeReturns<'_>,
) -> HeldParts {
    let lives = NameLives::of(function);
    let given = lives.relays().iter().map(|relay| relay.value).collect();
    let mut body = StoresAndParts {
        callees,
        given,
        read_out: HashSet::new(),
        parts_given_away: HashSet::new(),
        given_away: HashSet::new(),
        iterated: Vec::new(),
        steps: BodySteps::default(),
        stores: Vec::new(),
    };
    walk_hir_function(&mut body, function);

    let readers = Readers::of(&lives, &body);
    let stores = body.stores.iter();
    let read_past = stores
        .filter_map(|store| Some((store.node, readers.holder_past(store)?)))
        .collect();
    HeldParts {
        read_past,
        given_out_of: readers.owned_elsewhere,
    }
}

/// Where a store stands, which says how far a reader must live to be caught by it.
#[derive(Clone, Copy, PartialEq, Eq)]
enum StorePlace {
    /// The store is a statement: only what comes after it matters.
    Statement,
    /// An expression holds the statement, and may read on after the store.
    HeldByAnExpression,
    /// A loop runs over something read out of the target.
    UnderItsOwnLoop,
}

/// One `target = value;` of the body.
struct Store {
    node: HirNodeId,
    target: LocalId,
    at: Step,
    place: StorePlace,
}

impl Store {
    fn is_outlived_by(&self, reader: Life) -> bool {
        match self.place {
            StorePlace::UnderItsOwnLoop => true,
            StorePlace::HeldByAnExpression => reader.covers(self.at),
            StorePlace::Statement => reader.goes_past(self.at),
        }
    }
}

/// For each name, who holds something read out of it.
struct Readers {
    lives: HashMap<LocalId, Vec<Life>>,
    owned_elsewhere: HashSet<LocalId>,
}

impl Readers {
    fn of(lives: &NameLives, body: &StoresAndParts<'_>) -> Self {
        let mut readers = Self {
            lives: HashMap::new(),
            owned_elsewhere: body.parts_given_away.clone(),
        };
        let given_away = body.names_given_away_through(lives);
        for relay in lives.relays() {
            let reads_inside = relay.source != relay.holder && body.read_out.contains(&relay.value);
            if !reads_inside {
                continue;
            }
            let life = lives.of_name(relay.holder);
            readers.lives.entry(relay.source).or_default().push(life);
            if given_away.contains(&relay.holder) {
                readers.owned_elsewhere.insert(relay.source);
            }
        }
        readers
    }

    /// Who still holds a part of what `store` displaces, if anybody does.
    fn holder_past(&self, store: &Store) -> Option<PartHolder> {
        if self.owned_elsewhere.contains(&store.target) {
            return Some(PartHolder::AnOwner);
        }
        let mut lives = self.lives.get(&store.target).into_iter().flatten();
        let is_read = store.place == StorePlace::UnderItsOwnLoop
            || lives.any(|reader| store.is_outlived_by(*reader));
        is_read.then_some(PartHolder::AName)
    }
}

/// The walk that lists the stores, and tells the values read out of a name from the others.
struct StoresAndParts<'a> {
    callees: CalleeReturns<'a>,
    /// The values a name is given, by node.
    given: HashSet<HirNodeId>,
    /// Those of them that lie inside what another name holds.
    read_out: HashSet<HirNodeId>,
    /// The names something inside which was given to an owner.
    parts_given_away: HashSet<LocalId>,
    /// The names given to an owner whole.
    given_away: HashSet<LocalId>,
    /// The names each open `for … of` reads what it iterates out of.
    iterated: Vec<Vec<LocalId>>,
    steps: BodySteps,
    stores: Vec<Store>,
}

impl StoresAndParts<'_> {
    /// Whether `value` lies inside something a name holds. What comes out of a `new` or of
    /// a call that hands it over was read out of nothing; an array literal is made here
    /// too, and may hold what another name owns (`[p.node]`).
    fn is_read_out(&self, value: &HirExpr) -> bool {
        let is_new = matches!(
            self.callees.provenance_of(value),
            StorageProvenance::HandedOver | StorageProvenance::Made(MadeShape::Object)
        );
        value.peel_to_local().is_none() && !is_new
    }

    fn note_given(&mut self, value: &HirExpr) {
        if self.given.contains(&value.id) && self.is_read_out(value) {
            self.read_out.insert(value.id);
        }
    }

    /// A `match` over `scrutinee` binds names to what lies inside it.
    fn note_matched(&mut self, scrutinee: &HirExpr) {
        if scrutinee.peel_to_local().is_some() || self.is_read_out(scrutinee) {
            self.read_out.insert(scrutinee.id);
        }
    }

    /// `value` goes to a place or a callee that releases it.
    fn note_given_away(&mut self, value: &HirExpr) {
        if let Some(name) = value.peel_to_local() {
            self.given_away.insert(name);
        } else if self.is_read_out(value) {
            self.parts_given_away.extend(NamesLedInto::of(value));
        }
    }

    /// The names given away, and those something read out of or named after which was.
    fn names_given_away_through(&self, lives: &NameLives) -> HashSet<LocalId> {
        let mut read_out_of = Reach::new();
        for relay in lives.relays() {
            read_out_of.record(relay.holder, [relay.source]);
        }
        read_out_of.closure_of(&self.given_away | &self.parts_given_away)
    }

    fn note_store(&mut self, store: &HirExpr, target: LocalId, place: StorePlace) {
        let is_iterated = self.iterated.iter().flatten().any(|name| *name == target);
        self.stores.push(Store {
            node: store.id,
            target,
            at: self.steps.current(),
            place: match is_iterated {
                true => StorePlace::UnderItsOwnLoop,
                false => place,
            },
        });
    }

    /// The operands of `expr` whose new holder releases them. A literal is left out: the
    /// value it makes is followed under the name it is given.
    fn operands_given_away<'e>(&self, expr: &'e HirExpr) -> Vec<&'e HirExpr> {
        let is_literal = matches!(
            expr.kind,
            HirExprKind::StructInit(_)
                | HirExprKind::TupleInit(_)
                | HirExprKind::EnumCtor { .. }
                | HirExprKind::ArrayInit(_)
                | HirExprKind::HeapArrayInit { .. }
                | HirExprKind::ArrayRepeat { .. }
                | HirExprKind::ArrayConcat { .. }
        );
        match is_literal {
            true => Vec::new(),
            false => aliased_operands(expr, self.callees.facts),
        }
    }
}

impl HirVisit for StoresAndParts<'_> {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        self.steps.enter_stmt(stmt);
        if let HirStmtKind::ForOf(each) = &stmt.kind {
            self.iterated.push(NamesLedInto::of(&each.iterable));
        }
        walk_hir_stmt(self, stmt);
        if matches!(stmt.kind, HirStmtKind::ForOf(_)) {
            self.iterated.pop();
        }
        if stmt.kind.is_loop() {
            self.steps.leave_loop();
        }
    }

    fn visit_expr(&mut self, expr: &HirExpr) {
        let place = match self.steps.is_held_by_an_expression() {
            true => StorePlace::HeldByAnExpression,
            false => StorePlace::Statement,
        };
        self.steps.enter_expr(expr);
        self.note_given(expr);
        if let HirExprKind::Match(matched) = &expr.kind {
            self.note_matched(&matched.scrutinee);
        }
        match expr.stored_into_local() {
            Some((target, _)) => self.note_store(expr, target, place),
            None => {
                for operand in self.operands_given_away(expr) {
                    self.note_given_away(operand);
                }
            }
        }
        walk_hir_expr(self, expr);
        self.steps.leave_expr(expr);
    }
}

#[cfg(test)]
#[path = "read_past_store_tests.rs"]
mod tests;

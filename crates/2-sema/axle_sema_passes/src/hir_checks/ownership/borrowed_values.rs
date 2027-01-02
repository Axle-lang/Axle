//! The one reading of what a value names of the objects a function borrows.
//!
//! ```text
//!  fn job(b : Box) {
//!      b.cell                        `b.cell`
//!      b.get()                       a part of `b`: `get` hands back `self.cell`
//!      b.cells[0]                    a part of `b.cells`
//!      let c = b.get();   c          a part of `b`, through the local
//!      let p = Pair { x: b.cell, y: new Cell() };
//!      p.x                           `b.cell`
//!      p.y                           nothing: the function made it
//!  }
//! ```
//!
//! The borrowed object is a parameter that is not `own`, or the receiver. So is the object
//! of a `Shared<T>`, whoever holds the handle: its handles release it, and a second owner
//! would too.
//!
//! ```text
//!  let s = share new Box();
//!  s.cell                        `s.cell`
//!  s.get()                       a part of `s`: the call reads the object of the handle
//! ```
//!
//! Two checks read this: `lent_result` (E0513, a new owner) and `launch_borrow` (E0509, a
//! task). They differ in what they refuse, never in what a value names.
//!
//! Which results still belong to an argument is read from [`LentResults`], and what a local
//! is bound to from [`PlaceAliases`]. The reader walks the body as an [`AliasWalk`] and
//! reports each declaration and each store, once its operands were walked.
//!
//! Entry: the author's bodies, before any inliner. Exit: nothing is changed.

use std::collections::HashSet;

use axle_hir_core::ids::{LocalId, ParamId};
use axle_hir_core::positions::FieldIndex;

use axle_hir::expr::{
    Binding, FieldWrite, HirAssignExpr, HirCallExpr, HirExpr, HirExprKind, HirLValue,
};
use axle_hir::program::HirFunction;
use axle_hir::stmt::HirVariableDecl;

use axle_sema_facts::ownership::retention::lent_results::LentResults;
use axle_sema_facts::ownership::retention::OwnershipFacts;

use self::borrowed::{Keeper, Within};
use super::place_aliases::PlaceAliases;

pub(super) use self::borrowed::{Borrowed, NewOwner, Place};

mod borrowed;

/// How a message names a handle no name was given to: `made().get()`.
const UNNAMED_HANDLE: &str = "Shared<T>";

/// What the values of one function name of the objects it borrows, at one point of a walk.
pub(super) struct BorrowedValues<'a> {
    pub(super) facts: &'a OwnershipFacts,
    lent_results: &'a LentResults,
    function: &'a HirFunction,
    /// What each local is bound to.
    pub(super) aliases: PlaceAliases<Borrowed>,
    /// The arrays two locals name: a store through one name fills the other's slots.
    arrays_named_twice: HashSet<LocalId>,
}

/// Where a store puts its value.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum StoredIn {
    /// A local, or a slot of an array this function made: judged where it goes in turn.
    ThisFrame,
    /// Any other place, which may outlive the call.
    Elsewhere,
}

/// A local array, or one of its rows.
struct LocalRow {
    array: LocalId,
    /// How many slots are read to reach the row: none for the array itself.
    depth: usize,
}

impl<'a> BorrowedValues<'a> {
    pub(super) fn of(
        function: &'a HirFunction,
        facts: &'a OwnershipFacts,
        lent_results: &'a LentResults,
    ) -> Self {
        Self {
            facts,
            lent_results,
            function,
            aliases: PlaceAliases::new(),
            arrays_named_twice: HashSet::new(),
        }
    }

    /// Everything `value` may name of a borrowed object. A choice carries what each of its
    /// values names, and a literal what it is made of.
    pub(super) fn named_by(&self, value: &HirExpr) -> Vec<Borrowed> {
        if let Some(handle) = value.shared_view_handle() {
            let objects = self.holders_behind(handle).into_iter();
            return objects.map(Borrowed::kept_by_handles).collect();
        }
        let value = value.peel_object_casts();
        if let Some(parts) = Self::literal_parts(value) {
            let parts = parts.into_iter();
            return parts
                .flat_map(|(within, part)| self.put_in(within, part))
                .collect();
        }
        if let Some(choices) = value.value_children() {
            let choices = choices.into_iter();
            return choices.flat_map(|choice| self.named_by(choice)).collect();
        }
        self.named_by_a_read(value)
    }

    /// What a literal is made of, and where each part goes; `None` for anything else.
    fn literal_parts(value: &HirExpr) -> Option<Vec<(Within, &HirExpr)>> {
        if let Some(elements) = value.as_array_literal() {
            return Some(elements.iter().map(|part| (Within::Slot, part)).collect());
        }
        let literal = value.peel_casts();
        if let HirExprKind::StructInit(init) = &literal.kind {
            let fields = init.fields.iter();
            let parts = fields.map(|field| (Within::Member(field.index), &field.value));
            return Some(parts.collect());
        }
        if let HirExprKind::TupleInit(values) = &literal.kind {
            let parts = FieldIndex::numbered(values);
            return Some(parts.map(|(at, part)| (Within::Member(at), part)).collect());
        }
        if let HirExprKind::EnumCtor { payload, .. } = &literal.kind {
            return Some(payload.iter().map(|part| (Within::Payload, part)).collect());
        }
        None
    }

    /// What `part` names once it sits `within` a value of this function. A number, a
    /// `string` and a counted handle are copied or counted there.
    fn put_in(&self, within: Within, part: &HirExpr) -> Vec<Borrowed> {
        if !self.facts.names_an_object(&part.ty) {
            return Vec::new();
        }
        let named = self.named_by(part).into_iter();
        named.map(|borrowed| borrowed.put_in(within)).collect()
    }

    fn named_by_a_read(&self, value: &HirExpr) -> Vec<Borrowed> {
        if let HirExprKind::Field(read) | HirExprKind::SafeField(read) = &value.kind {
            let holders = self.holders_behind(&read.receiver).into_iter();
            return holders
                .filter_map(|holder| holder.field(read.slot()))
                .collect();
        }
        if let HirExprKind::TupleAccess { base, index } = &value.kind {
            let holders = self.named_by(base).into_iter();
            return holders
                .filter_map(|holder| holder.position(*index))
                .collect();
        }
        if let HirExprKind::Index(read) = &value.kind {
            let holders = self.named_by(&read.receiver).into_iter();
            return holders.filter_map(Borrowed::read_from_a_slot).collect();
        }
        if let HirExprKind::Call(call) = &value.kind {
            return self.lent_by_call(call);
        }
        let binding = match matches!(value.kind, HirExprKind::SelfExpr) {
            true => self.function.receiver_param().map(Binding::Param),
            false => Binding::named_by(value),
        };
        let borrowed = match binding {
            Some(Binding::Local(local)) => self.aliases.places(local).to_vec(),
            Some(Binding::Param(param)) => self.borrowed_param(param).into_iter().collect(),
            None => Vec::new(),
        };
        match binding {
            Some(handle) if borrowed.is_empty() && value.ty.is_strong_refcounted() => {
                vec![Self::counted_object(self.name_of(handle))]
            }
            Some(_) | None => borrowed,
        }
    }

    /// What a field of `receiver` is read out of. A handle leads to the object it counts,
    /// wherever the handle itself was read from.
    fn holders_behind(&self, receiver: &HirExpr) -> Vec<Borrowed> {
        let named = self.named_by(receiver);
        if !receiver.ty.is_strong_refcounted() {
            return named;
        }
        if named.is_empty() {
            return vec![Self::counted_object(UNNAMED_HANDLE)];
        }
        let named = named.into_iter();
        named.map(Borrowed::behind_a_handle).collect()
    }

    fn counted_object(handle: &str) -> Borrowed {
        Borrowed::in_place(Place {
            owner: handle.to_owned(),
            kept_by: Keeper::Handles,
            fields: Vec::new(),
        })
    }

    fn name_of(&self, handle: Binding) -> &str {
        let name = match handle {
            Binding::Local(local) => self.function.local(local).map(|local| &local.name),
            Binding::Param(param) => {
                let mut params = self.function.params.iter();
                let declared = params.find(|declared| declared.id == param);
                declared.map(|declared| &declared.name)
            }
        };
        name.map_or(UNNAMED_HANDLE, String::as_str)
    }

    /// `param` as an object the caller still owns, which one declared `own` is not.
    fn borrowed_param(&self, param: ParamId) -> Option<Borrowed> {
        let mut params = self.function.params.iter();
        let declared = params.find(|declared| declared.id == param)?;
        let is_given = declared.ownership.retains_argument();
        (!is_given).then(|| {
            Borrowed::in_place(Place {
                owner: declared.name.clone(),
                kept_by: Keeper::Caller,
                fields: Vec::new(),
            })
        })
    }

    fn lent_by_call(&self, call: &HirCallExpr) -> Vec<Borrowed> {
        let lenders = self.lent_results.lenders_of(call, self.facts).into_iter();
        lenders
            .flat_map(|lender| {
                let named = self.named_by(lender.argument).into_iter();
                named.map(move |borrowed| borrowed.handed_back(lender.part))
            })
            .collect()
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

    /// The local whose slot `target` is, in one of its rows or not, when its array is this
    /// function's: it carries what its slots are given. An array literal fills its buffer
    /// that way.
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

    /// Who receives the value `expr` gives away.
    pub(super) fn new_owner(&self, expr: &HirExpr) -> NewOwner {
        let HirExprKind::Assign(_) = &expr.kind else {
            return NewOwner::Callee;
        };
        let field = expr.field_write();
        let replaced = field.and_then(|field| self.place_replaced_by(field));
        NewOwner::Place { replaced }
    }

    /// The place whose value `store` replaces, when it is one place of a borrowed object.
    fn place_replaced_by(&self, store: FieldWrite<'_>) -> Option<Place> {
        let holders = self.holders_behind(store.receiver);
        let [holder] = holders.as_slice() else {
            return None;
        };
        let holder = holder.read_in_place()?;
        Some(holder.clone().field(store.slot()))
    }

    pub(super) fn record_declaration(&mut self, decl: &HirVariableDecl) {
        self.rebind(decl.local, decl.init.as_ref());
    }

    /// Follows the value of `store` into this frame, and says whether it went there.
    pub(super) fn record_store(&mut self, store: &HirAssignExpr) -> StoredIn {
        if let HirLValue::Local(local) = &store.target {
            self.rebind(*local, Some(&store.value));
            return StoredIn::ThisFrame;
        }
        let Some(row) = self.array_of_this_frame(&store.target) else {
            return StoredIn::Elsewhere;
        };
        let mut held = self.put_in(Within::Slot, &store.value);
        for _ in 0..row.depth {
            held = Self::one_row_further(held);
        }
        self.aliases.also_holds(row.array, held);
        StoredIn::ThisFrame
    }

    fn one_row_further(held: Vec<Borrowed>) -> Vec<Borrowed> {
        let held = held.into_iter();
        held.map(|held| held.put_in(Within::Slot)).collect()
    }

    fn rebind(&mut self, local: LocalId, value: Option<&HirExpr>) {
        self.note_second_name(local, value);
        let named = value.map(|value| self.named_by(value));
        self.aliases.rebind(local, named.unwrap_or_default());
    }

    fn note_second_name(&mut self, local: LocalId, value: Option<&HirExpr>) {
        let array = value.filter(|value| value.ty.peel_array().is_some());
        if let Some(first) = array.and_then(Self::local_row) {
            self.arrays_named_twice.extend([first.array, local]);
        }
    }
}

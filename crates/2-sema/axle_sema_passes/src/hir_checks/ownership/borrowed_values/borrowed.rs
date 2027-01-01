//! What a value names of the objects a function borrows: the place, how the value came
//! out of it, and what the function put it in.

use axle_hir_core::positions::FieldIndex;
use axle_hir_core::verdict::FieldSlot;

use axle_hir::program::HirProgram;

use axle_sema_facts::ownership::retention::lent_results::LentPart;

/// Who releases an object this function only reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Keeper {
    /// The caller, which lent it for the call.
    Caller,
    /// The handles of a `Shared<T>`: the last one to go releases it.
    Handles,
}

/// A place inside an object this function borrows: the borrowed name, then the fields
/// read on the way.
#[derive(Debug, Clone, PartialEq)]
pub(in super::super) struct Place {
    pub(in super::super) owner: String,
    pub(super) kept_by: Keeper,
    pub(super) fields: Vec<FieldSlot>,
}

impl Place {
    pub(super) fn field(mut self, field: FieldSlot) -> Self {
        self.fields.push(field);
        self
    }

    /// Whether the caller releases this place, and may do so as soon as the call returns.
    pub(in super::super) fn is_kept_by_the_caller(&self) -> bool {
        self.kept_by == Keeper::Caller
    }

    pub(super) fn is_inside(&self, holder: &Place) -> bool {
        self.owner == holder.owner && self.fields.starts_with(&holder.fields)
    }

    /// The place as the source spells it: `b`, `self.pool.gate`.
    pub(in super::super) fn spelled(&self, program: &HirProgram) -> String {
        let fields = self.fields.iter();
        let names =
            fields.map_while(|field| program.declared_field_name(field.origin, field.index));
        names.fold(self.owner.clone(), |path, name| format!("{path}.{name}"))
    }
}

/// Who receives a value that is given away.
#[derive(Debug)]
pub(in super::super) enum NewOwner {
    /// A callee or a constructor, which may release it at once.
    Callee,
    /// A place, and the one of a borrowed object whose value it replaces, if it is one.
    Place { replaced: Option<Place> },
}

/// How a value came out of the place it is borrowed from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Reached {
    /// The object at the place, read here.
    InPlace,
    /// Something inside that object, read here: `n` once a loop has run `n = n.next;`.
    Inside,
    /// Something inside that object, handed on by a call or by what the function put it
    /// in: no other check follows it back to its owner.
    Relayed,
}

impl Reached {
    /// How something inside a value reached this way is reached, read here.
    fn inside(self) -> Self {
        match self {
            Self::InPlace | Self::Inside => Self::Inside,
            Self::Relayed => Self::Relayed,
        }
    }
}

/// Where a value sits in what the function put it in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Within {
    /// Any slot of an array: which one is not followed.
    Slot,
    /// This field of a struct, or this position of a tuple.
    Member(FieldIndex),
    /// The payload of an enum.
    Payload,
}

/// What a value names of the objects this function borrows.
#[derive(Debug, Clone, PartialEq)]
pub(in super::super) struct Borrowed {
    place: Place,
    reached: Reached,
    /// Whether an array of the borrowed object was crossed.
    part: LentPart,
    /// What is read before the borrowed object is met, the last one first: nothing when
    /// the value is that object, two slots for an array of this function whose rows hold it.
    around: Vec<Within>,
}

impl Borrowed {
    /// The object at `place`, read here.
    pub(super) fn in_place(place: Place) -> Self {
        Borrowed {
            place,
            reached: Reached::InPlace,
            part: LentPart::Object,
            around: Vec::new(),
        }
    }

    /// The object counted by this handle. The slot an array keeps the handle in is no slot
    /// of the object.
    pub(super) fn behind_a_handle(self) -> Self {
        Borrowed {
            part: LentPart::Object,
            ..self
        }
    }

    /// This object, released by its handles and not by the caller.
    pub(super) fn kept_by_handles(mut self) -> Self {
        self.place.kept_by = Keeper::Handles;
        self
    }

    /// The value read one `field` further, `None` when the function put the borrowed
    /// object in another field. A field met twice is not spelled again, so a walk down a
    /// list names finitely many places.
    pub(super) fn field(self, field: FieldSlot) -> Option<Self> {
        if !self.around.is_empty() {
            return self.taken_out_of(Within::Member(field.index));
        }
        Some(match self.reached {
            Reached::InPlace if self.place.fields.contains(&field) => Borrowed {
                reached: Reached::Inside,
                ..self
            },
            Reached::InPlace => Borrowed {
                place: self.place.field(field),
                ..self
            },
            Reached::Inside | Reached::Relayed => self,
        })
    }

    /// The value at `position` of this tuple, `None` when the function put the borrowed
    /// object at another one.
    pub(super) fn position(self, position: FieldIndex) -> Option<Self> {
        if !self.around.is_empty() {
            return self.taken_out_of(Within::Member(position));
        }
        Some(Borrowed {
            reached: self.reached.inside(),
            ..self
        })
    }

    /// The `part` of this value a call handed back. The call may have read it anywhere in
    /// what the function put the borrowed object in.
    pub(super) fn handed_back(self, part: LentPart) -> Self {
        let is_the_object = self.around.is_empty();
        let part = match (part, is_the_object) {
            (LentPart::Slot, true) => LentPart::Slot,
            (LentPart::Slot, false) | (LentPart::Object, _) => self.part,
        };
        Borrowed {
            place: self.place,
            reached: Reached::Relayed,
            part,
            around: Vec::new(),
        }
    }

    /// This value once the function put it there.
    pub(super) fn put_in(mut self, within: Within) -> Self {
        self.around.push(within);
        self
    }

    /// This value read back from `within`, `None` when it was put elsewhere.
    fn taken_out_of(mut self, within: Within) -> Option<Self> {
        let is_there = self.around.pop() == Some(within);
        is_there.then_some(Borrowed {
            reached: Reached::Relayed,
            ..self
        })
    }

    /// What a slot of this value gives: what an array of the function was given, or an
    /// element of a borrowed array.
    pub(super) fn read_from_a_slot(self) -> Option<Self> {
        if !self.around.is_empty() {
            return self.taken_out_of(Within::Slot);
        }
        Some(Borrowed {
            reached: self.reached.inside(),
            part: LentPart::Slot,
            ..self
        })
    }

    pub(super) fn is_held_in_a_slot(&self) -> bool {
        self.around.last() == Some(&Within::Slot)
    }

    /// The place whose owner releases this value.
    pub(in super::super) fn place(&self) -> &Place {
        &self.place
    }

    /// The place this object sits at, when it was read there.
    pub(super) fn read_in_place(&self) -> Option<&Place> {
        (self.reached == Reached::InPlace && self.around.is_empty()).then_some(&self.place)
    }

    /// The place that still owns this value once `receiver` has it, `None` when the gift is
    /// allowed or judged elsewhere:
    ///
    /// - a plain read is judged by `borrow_escape` and by the ownership flow;
    /// - a part of what a store replaces gains no second owner: `self.head = first.after();`;
    /// - a slot whose object is stored elsewhere is left out of its array's releases.
    pub(in super::super) fn lender_against(self, receiver: &NewOwner) -> Option<Place> {
        let is_relayed = self.reached == Reached::Relayed;
        let is_refused = match receiver {
            NewOwner::Callee => true,
            NewOwner::Place { replaced } => {
                let is_put_back = replaced
                    .as_ref()
                    .is_some_and(|replaced| self.place.is_inside(replaced));
                self.part == LentPart::Object && !is_put_back
            }
        };
        (is_relayed && is_refused).then_some(self.place)
    }
}

//! What a value names of the objects a function borrows: the place, how the value came
//! out of it, and how many arrays of the function hold it.

use axle_hir_core::verdict::FieldSlot;

use axle_sema_facts::ownership::retention::lent_results::LentPart;

/// A place inside an object this function borrows: the borrowed name, then the fields
/// read on the way.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Place {
    pub(super) owner: String,
    pub(super) fields: Vec<FieldSlot>,
}

impl Place {
    pub(super) fn field(mut self, field: FieldSlot) -> Self {
        self.fields.push(field);
        self
    }

    pub(super) fn is_inside(&self, holder: &Place) -> bool {
        self.owner == holder.owner && self.fields.starts_with(&holder.fields)
    }
}

/// Who receives a value that is given away.
#[derive(Debug)]
pub(super) enum NewOwner {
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
    /// Something inside that object, handed on by a call or by a slot of a local array:
    /// no other check follows it back to its owner.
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

/// What a value names of the objects this function borrows.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Borrowed {
    place: Place,
    reached: Reached,
    /// Whether an array of the borrowed object was crossed.
    part: LentPart,
    /// How many slots are read before the borrowed object is met: none when the value is
    /// that object, two for an array of this function whose rows hold it.
    slots_around: usize,
}

impl Borrowed {
    /// The object at `place`, read here.
    pub(super) fn in_place(place: Place) -> Self {
        Borrowed {
            place,
            reached: Reached::InPlace,
            part: LentPart::Object,
            slots_around: 0,
        }
    }

    /// The value read one `field` further. A field met twice is not spelled again, so a
    /// walk down a list names finitely many places.
    pub(super) fn field(self, field: FieldSlot) -> Self {
        match self.reached {
            Reached::InPlace if self.place.fields.contains(&field) => Borrowed {
                reached: Reached::Inside,
                ..self
            },
            Reached::InPlace => Borrowed {
                place: self.place.field(field),
                ..self
            },
            Reached::Inside | Reached::Relayed => self,
        }
    }

    /// The `part` of this value a call handed back.
    pub(super) fn handed_back(self, part: LentPart) -> Self {
        let read = match part {
            LentPart::Object => self,
            LentPart::Slot => self.read_from_a_slot(),
        };
        Borrowed {
            reached: Reached::Relayed,
            slots_around: 0,
            ..read
        }
    }

    /// This value once an array of the function holds it, `depth` slots down.
    pub(super) fn put_in_slots(self, depth: usize) -> Self {
        Borrowed {
            slots_around: self.slots_around + depth,
            ..self
        }
    }

    /// What a slot of this value gives: what an array of the function was given, or an
    /// element of a borrowed array.
    pub(super) fn read_from_a_slot(self) -> Self {
        match self.slots_around.checked_sub(1) {
            Some(slots_around) => Borrowed {
                reached: Reached::Relayed,
                slots_around,
                ..self
            },
            None => Borrowed {
                reached: self.reached.inside(),
                part: LentPart::Slot,
                ..self
            },
        }
    }

    pub(super) fn is_held_in_a_slot(&self) -> bool {
        self.slots_around > 0
    }

    /// The place this object sits at, when it was read there.
    pub(super) fn read_in_place(&self) -> Option<&Place> {
        (self.reached == Reached::InPlace).then_some(&self.place)
    }

    /// The place that still owns this value once `receiver` has it, `None` when the gift is
    /// allowed or judged elsewhere:
    ///
    /// - a plain read is judged by `borrow_escape` and by the ownership flow;
    /// - a part of what a store replaces gains no second owner: `self.head = first.after();`;
    /// - a slot whose object is stored elsewhere is left out of its array's releases.
    pub(super) fn lender_against(self, receiver: &NewOwner) -> Option<Place> {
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

//! Who holds which object of an array field, over the whole program.
//!
//! Entry: the facts [`super::scan`] reads in each body, in any order. Exit: the fields a
//! given object may come from.

use axle_hir_core::ids::{FunctionId, HirNodeId};
use axle_hir_core::verdict::FieldSlot;

use axle_hir::expr::Binding;

use axle_sema_ownership::reach::Reach;

use super::SlotDeparture;

/// Who holds a value.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) enum Holder {
    /// A name of a body.
    Name(FunctionId, Binding),
    /// The result of a call to a body.
    Result(FunctionId),
}

/// Where an object may be read from.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) enum Source {
    /// The holder is the object.
    Value(Holder),
    /// A slot of the array the holder is.
    SlotOf(Holder),
    /// A slot of the array a field holds.
    Field(FieldRead),
}

/// An array field, and the object it is read out of.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) struct FieldRead {
    pub(super) field: FieldSlot,
    pub(super) owner: Owner,
}

/// Which object a field belongs to, as far as two mentions of it can be told to agree.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) enum Owner {
    /// The `self` of this method, which nothing rebinds.
    SelfOf(FunctionId),
    /// Any other: two mentions may be two objects.
    Unknown,
}

/// A value given to another owner.
pub(super) struct Gift {
    pub(super) function: FunctionId,
    pub(super) value: HirNodeId,
    pub(super) read_from: Vec<Source>,
    pub(super) receiver: Receiver,
}

/// Who receives a value, as far as it decides which fields keep their objects.
#[derive(Clone, Copy)]
pub(super) enum Receiver {
    /// A holder with a life of its own: no field keeps an object that goes to it.
    Other,
    /// A field that takes a whole array: what came from it goes back to it.
    Array(FieldRead),
    /// A slot of an array field of this object. A slot filled out of another field has
    /// two holders, so its own field releases nothing: a field of the same object, which
    /// ends with it, keeps its objects.
    SlotIn(Owner),
}

impl Receiver {
    /// Whether the field `read` still releases the object it sent here.
    fn leaves_it_to(self, read: FieldRead) -> bool {
        match self {
            Receiver::Other => false,
            Receiver::Array(refilled) => read == refilled,
            Receiver::SlotIn(owner) => owner != Owner::Unknown && read.owner == owner,
        }
    }
}

/// Where every object of the program may come from, and which are given away.
#[derive(Default)]
pub(super) struct ObjectFlow {
    pub(super) sources: Reach<Source>,
    pub(super) gifts: Vec<Gift>,
}

impl ObjectFlow {
    /// The array fields each gift takes an object of.
    pub(super) fn departures(&self) -> Vec<SlotDeparture> {
        self.gifts
            .iter()
            .flat_map(|gift| {
                self.sources
                    .closure_of(gift.read_from.iter().copied())
                    .into_iter()
                    .filter_map(Source::field)
                    .filter(|read| !gift.receiver.leaves_it_to(*read))
                    .map(|read| SlotDeparture {
                        field: read.field,
                        function: gift.function,
                        value: gift.value,
                    })
            })
            .collect()
    }
}

impl Source {
    fn field(self) -> Option<FieldRead> {
        match self {
            Source::Field(read) => Some(read),
            Source::Value(_) | Source::SlotOf(_) => None,
        }
    }
}

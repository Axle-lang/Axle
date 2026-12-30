//! How one owned value is released, named once for every place that holds one: a
//! field its object tears down, a payload its enum does.
//!
//! Entry: the holder has been asked whether it owns the value. Exit: the release
//! that value is owed, never who runs it nor on which path.

use crate::ids::TypeId;
use crate::verdict::{ArrayElementCleanup, InlineSlots};

/// The release one owned value is owed.
///
/// A shape says how, and only how: a holder that may not be the only one keeps
/// the shape and withholds the release.
#[derive(Debug, Clone, PartialEq)]
pub enum ReleaseShape {
    /// A `string` its holder allocated or was given.
    String,
    /// One heap object, and the class it is held under; `None` for a pointee
    /// that is not a class, which has nothing to run before its block goes.
    ///
    /// The class is named whether or not it has a destructor. Naming it only
    /// then would answer a second question here, and the answer changes as
    /// destructors are synthesised.
    Object(Option<TypeId>),
    /// A `Shared<T>`: one strong reference, and the class whose teardown the last
    /// one runs, `None` for a pointee that is not a class.
    Shared(Option<TypeId>),
    /// A `Weak<T>`: one weak reference, never the object.
    Weak,
    /// A `T[]`: what each slot is owed, then the buffer.
    Array(ArrayElementCleanup),
    /// A `T[N]`, laid out inside its holder: each slot in place, and nothing freed
    /// after them.
    Slots(InlineSlots),
    /// A value with a teardown of its own, laid out inside its holder: the
    /// teardown runs in place and nothing is freed.
    Value(TypeId),
    /// An enum value, laid out inside its holder: its tag says which payload is
    /// owed a release.
    Enum(TypeId),
}

impl ReleaseShape {
    /// `true` for an enum value. Whoever releases one must have proven that the payload
    /// has no second holder; this only names the shape.
    pub fn is_enum(&self) -> bool {
        matches!(self, ReleaseShape::Enum(_))
    }
}

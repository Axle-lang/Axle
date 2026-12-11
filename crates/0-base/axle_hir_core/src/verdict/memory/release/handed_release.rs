//! What a launch owes an argument it hands to its target: where the task's
//! reference to a co-owned value is counted, and the release a transferred
//! argument is owed once the target returns.

use crate::ids::{FunctionId, TypeId};
use crate::verdict::ArrayElementCleanup;

/// Where the task's reference to a co-owned `Shared<T>` argument comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum CountSource {
    /// The frame keeps its own reference, so the launch raises the count once
    /// for the task when it packs the argument.
    Raised,
    /// The argument is a fresh reference nothing else holds (an allocation, a
    /// call result): the task takes that count over and raises none.
    Handed,
}

/// The release a transferred argument is owed once the target returns — the
/// same release the launching frame would have run at its scope exit.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum HandedRelease {
    /// An owned `string`: `axle_string_free`.
    String,
    /// A single heap object: its class destructor, then `libc::free`. The class
    /// is the object's, whether or not it has a destructor.
    Object(Option<TypeId>),
    /// A dynamic `T[]`: the element walk this cleanup names, then the buffer.
    Array(ArrayElementCleanup),
    /// A struct value whose type owns heap fields: its destructor over the
    /// worker's copy, which the frame reclaims.
    Struct(TypeId),
    /// A stdlib handle-class instance — an `i64` box address, not storage the frame owns,
    /// so `free` would be handed a number. The release is the class's native
    /// `__release` ([`axle_hir_core::naming::HANDLE_RELEASE_METHOD`]), the same call
    /// `drop_insertion` stamps at a handle local's scope exit. Carries the
    /// resolved [`FunctionId`] — read off
    /// `HirProgram::stdlib_handle_teardowns` by the pass that stamps
    /// it — so codegen needs no second lookup.
    Handle(FunctionId),
    /// A `Trait` value: the concrete class, hence its destructor, is known
    /// only from the object's type tag, so the worker runs the trait's tag
    /// dispatch (destructor, then free) exactly as the frame's scope exit
    /// would.
    Trait(TypeId),
}

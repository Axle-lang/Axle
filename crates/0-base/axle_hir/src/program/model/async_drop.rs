//! What a coroutine frame owns, and how each piece is released.
//!
//! One entry per frame field the coroutine is the last owner of. Written by
//! `async_lowering`, read by codegen, walked by the runtime — a fact none of
//! the three may re-derive, since nothing downstream can recover which locals
//! sema hoisted onto the frame.

use crate::ids::TypeId;

/// One owned field of a coroutine frame.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct AsyncFrameDrop {
    /// Index of the field in the frame struct — the same index every other
    /// frame access is addressed by, so codegen resolves the byte offset
    /// through the layout rather than carrying a second copy of it.
    pub field: u32,
    /// The release this field needs.
    pub kind: AsyncDropKind,
}

/// How one owned payload is released, in the vocabulary the runtime reads.
///
/// An enum rather than the `i64` that crosses the ABI (CONV-015), spelled once
/// at the crossing. The kind is the release `drop_insertion` chose for the
/// field (`async_lowering::release_nulling` reads it off that statement), so a
/// release with no runtime counterpart — a `T[]`'s header-bearing buffer — gets
/// no entry rather than a wrong one: a leak on cancel, never a double free.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum AsyncDropKind {
    /// An owned `string` — `axle_string_free`.
    String,
    /// A `Shared<T>` strong reference — a refcount decrement, then the class
    /// destructor and the shared free on the last drop. Carries the class so
    /// codegen can resolve that destructor.
    Shared(TypeId),
    /// A single owned heap object — the class destructor, then `free`.
    Owned(TypeId),
}

impl AsyncDropKind {
    /// The class whose destructor this release runs, if any.
    pub fn class(self) -> Option<TypeId> {
        match self {
            Self::String => None,
            Self::Shared(id) | Self::Owned(id) => Some(id),
        }
    }

    /// The [`axle_common::abi`] discriminant the runtime switches on.
    pub fn abi_discriminant(self) -> i64 {
        match self {
            Self::String => axle_common::abi::ASYNC_DROP_STRING,
            Self::Shared(_) => axle_common::abi::ASYNC_DROP_SHARED,
            Self::Owned(_) => axle_common::abi::ASYNC_DROP_OWNED,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The discriminants are the ABI's, not a second numbering.
    #[test]
    fn test_abi_discriminant_is_the_shared_vocabulary() {
        let id = TypeId::new(1);
        assert_eq!(
            AsyncDropKind::String.abi_discriminant(),
            axle_common::abi::ASYNC_DROP_STRING
        );
        assert_eq!(
            AsyncDropKind::Shared(id).abi_discriminant(),
            axle_common::abi::ASYNC_DROP_SHARED
        );
        assert_eq!(
            AsyncDropKind::Owned(id).abi_discriminant(),
            axle_common::abi::ASYNC_DROP_OWNED
        );
    }
}

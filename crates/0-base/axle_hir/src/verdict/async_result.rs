//! What becomes of a coroutine's result when its frame dies unconsumed.
//!
//! Destined for [`crate::HirFunction`]; written by the async lowering, read by
//! codegen's coroutine-frame teardown.

use serde::{Deserialize, Serialize};

use crate::expr::RefcountAtomicity;
use crate::ids::TypeId;
use crate::stmt::ArrayElementCleanup;

/// The release a coroutine frame owes its result slot on a path that never
/// handed the value to anyone — a cancellation, or an exception unwinding past
/// the `await`.
///
/// The frame owns the result until something consumes it. On the consuming path
/// ownership moves to the awaiter and the frame owes nothing; on every other
/// path the frame is the last owner, and what "release" means depends entirely
/// on the result's type.
///
/// # Which way "conservative" runs
///
/// [`AsyncResultDrop::None`] releases nothing. It protects against releasing a
/// value the awaiter already took — a double free — and it costs a leak of one
/// result per abandoned frame. That is the correct direction: the leak is
/// bounded and observable in memory, while the double free is a crash or silent
/// corruption. It is also the honest default for a scalar result, which is the
/// common case.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum AsyncResultDrop {
    /// Nothing to release: a scalar result, or a result the frame does not own.
    /// The default.
    #[default]
    None,
    /// The result is an owned string buffer, released with the runtime's string
    /// free.
    OwnedString,
    /// The result is a shared handle: decrement the strong count, running
    /// `class`'s destructor on the last-reference branch when the class has one.
    /// `atomicity` is the same class-wide fact every other refcount site on this
    /// class carries, so the abandoned-frame decrement and the ordinary ones
    /// cannot disagree on shape.
    SharedRelease {
        class: Option<TypeId>,
        atomicity: RefcountAtomicity,
    },
    /// The result is a heap-owned object: run `class`'s destructor when it has
    /// one, then free the allocation.
    OwnedObject { class: Option<TypeId> },
    /// The result is an owned dynamic array: walk the slots applying `element`,
    /// then free the buffer.
    OwnedArray { element: ArrayElementCleanup },
}

impl AsyncResultDrop {
    /// Whether the abandoned-frame path emits any release at all.
    pub fn releases_anything(&self) -> bool {
        match self {
            AsyncResultDrop::None => false,
            AsyncResultDrop::OwnedString
            | AsyncResultDrop::SharedRelease { .. }
            | AsyncResultDrop::OwnedObject { .. }
            | AsyncResultDrop::OwnedArray { .. } => true,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_async_result_drop_default_releases_nothing() {
        // A leak is the conservative direction against a result the awaiter has
        // already taken ownership of.
        let d = AsyncResultDrop::default();
        assert_eq!(d, AsyncResultDrop::None);
        assert!(!d.releases_anything());
    }

    #[test]
    fn test_async_result_drop_owning_variants_release() {
        assert!(AsyncResultDrop::OwnedString.releases_anything());
        assert!(AsyncResultDrop::OwnedObject {
            class: Some(TypeId::new(1))
        }
        .releases_anything());
        assert!(AsyncResultDrop::OwnedArray {
            element: ArrayElementCleanup::None
        }
        .releases_anything());
    }

    #[test]
    fn test_async_result_drop_round_trips_through_bincode() {
        let cfg = bincode::config::standard();
        let d = AsyncResultDrop::SharedRelease {
            class: Some(TypeId::new(4)),
            atomicity: RefcountAtomicity::default(),
        };
        let bytes = bincode::serde::encode_to_vec(&d, cfg).expect("encode");
        let (back, _): (AsyncResultDrop, usize) =
            bincode::serde::decode_from_slice(&bytes, cfg).expect("decode");
        assert_eq!(back, d);
    }
}

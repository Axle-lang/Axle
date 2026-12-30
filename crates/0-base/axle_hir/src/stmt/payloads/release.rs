//! What a compiler-inserted release names when the value is released in place.

use serde::{Deserialize, Serialize};

use axle_hir_core::ids::LocalId;
use axle_hir_core::positions::FieldIndex;

/// Where a value released in place is stored.
///
/// A value whose release reads parts of it, an enum's payload or a closure's
/// environment, is not handed to the release: the release reads it where it is.
/// `drop_insertion` names the local. A function cut as a machine keeps its
/// locals on its frame, so `machine_lowering` renames the storage to the field.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ReleasedStorage {
    /// The slot of a local.
    Local(LocalId),
    /// A field of the frame of the machine being resumed.
    FrameField(FieldIndex),
}

impl ReleasedStorage {
    /// The local released, or `None` for a frame field, which no local names.
    pub fn local(self) -> Option<LocalId> {
        match self {
            Self::Local(local) => Some(local),
            Self::FrameField(_) => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_released_storage_names_a_local_only_when_it_is_one() {
        const HELD: LocalId = LocalId::new(4);
        const FIELD: FieldIndex = FieldIndex::new(4);
        assert_eq!(ReleasedStorage::Local(HELD).local(), Some(HELD));
        assert_eq!(ReleasedStorage::FrameField(FIELD).local(), None);
    }
}

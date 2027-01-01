//! The slots of a `T[N]`, laid out where the array is: in the frame, or inside the
//! object that has it for a field.
//!
//! ```text
//!  T[]     ptr ──► header │ slot │ slot │ …     a buffer: walk it, then free it
//!  T[N]    slot │ slot                          no buffer and no header: release each
//!                                               slot in place, as many as the type says
//!  T[N][M] slot │ slot ║ slot │ slot            each slot is a row laid out in place, and
//!                                               the releases are those of its own slots
//! ```

use crate::ty::HirType;
use crate::verdict::ArrayElementCleanup;

/// The slots of one `T[N]` whose elements each owe a release.
#[derive(Debug, Clone, PartialEq)]
pub struct InlineSlots {
    /// The declared type of one slot.
    pub element: HirType,
    /// How many slots the type lays out.
    pub count: u64,
    /// What one slot holds.
    pub content: SlotContent,
}

/// What one slot of a `T[N]` holds.
#[derive(Debug, Clone, PartialEq)]
pub enum SlotContent {
    /// A value, and what releases it. Every one of these skips an empty slot.
    Value(ArrayElementCleanup),
    /// A `T[N]` laid out in the slot, whose own slots are released in its place.
    Row(Box<InlineSlots>),
}

impl InlineSlots {
    /// What releases one value, however many rows lie around it.
    pub fn value_release(&self) -> &ArrayElementCleanup {
        match &self.content {
            SlotContent::Value(release) => release,
            SlotContent::Row(row) => row.value_release(),
        }
    }
}

#[cfg(test)]
#[path = "inline_slots_tests.rs"]
mod inline_slots_tests;

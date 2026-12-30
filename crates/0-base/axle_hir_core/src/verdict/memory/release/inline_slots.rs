//! The slots of a `T[N]`, laid out where the array is: in the frame, or inside the
//! object that has it for a field.
//!
//! ```text
//!  T[]     ptr ──► header │ slot │ slot │ …     a buffer: walk it, then free it
//!  T[N]    slot │ slot                          no buffer and no header: release each
//!                                               slot in place, as many as the type says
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
    /// What releases one slot. Every one of these skips an empty slot.
    pub release: ArrayElementCleanup,
}

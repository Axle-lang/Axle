//! The reach of one store outside the storing frame.
//!
//! The verdict alone: the classification of a store is written beside the tree,
//! in `axle_hir`.

use crate::ids::ParamId;
use crate::verdict::FieldSlot;

/// The reach of one store outside the storing frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StoreShape {
    /// Rebinds a local of the frame, or a place that failed to lower.
    OwnLocal,
    /// Rebinds a parameter. The callee's own copy unless the parameter is
    /// passed by address, which only its declaration says.
    Parameter(ParamId),
    /// A scalar into a field of a class object: it cannot move an array (an
    /// array lives behind a pointer slot, and a scalar is not one), and the
    /// slot it fills is named so a reader can ask its own facts against it.
    ScalarField(FieldSlot),
    /// A scalar into an element of an array-typed place: inside the buffer,
    /// above the `[capacity | length]` header.
    ScalarElement,
    /// Anything else.
    Unbounded,
}

//! What an expression allocates where it is written.
//!
//! The verdict alone: the method that answers it for an expression is written
//! beside the tree, in `axle_hir`.

/// What an expression allocates where it is written — see
/// [`HirExpr::allocation_shape`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AllocationShape {
    /// A single owned object (`new T(..)`).
    Object,
    /// A new array buffer built from nothing: `new T[n]`, a literal, a repeat.
    ArrayBuffer,
    /// A new array buffer copied from other arrays (`[...a, b]`, `a + b`).
    ArrayConcat,
    /// A new `string` buffer copied from other strings.
    StringConcat,
}

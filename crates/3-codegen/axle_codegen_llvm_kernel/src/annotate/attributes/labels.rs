//! The LLVM words of the attribute layer: the spellings of its valued
//! attributes, each the name the linked LLVM resolves.
//!
//! Entry: none; constants only. Exit: each spelling is the one LLVM reads by
//! name, so a rename is an edit here and nowhere else.

/// LLVM spelling of the integer-valued `allocsize` function attribute.
pub(super) const LL_ALLOCSIZE: &str = "allocsize";
/// LLVM spelling of the integer-valued `allockind` function attribute.
pub(super) const LL_ALLOCKIND: &str = "allockind";
/// LLVM spelling of the typed `memory(…)` function attribute.
pub(super) const LL_MEMORY: &str = "memory";
/// LLVM spelling of the integer-valued `dereferenceable` param attribute.
pub(super) const LL_DEREFERENCEABLE: &str = "dereferenceable";
/// LLVM spelling of the allocator form: `n` live bytes, or null.
pub(super) const LL_DEREFERENCEABLE_OR_NULL: &str = "dereferenceable_or_null";
/// LLVM spelling of the integer-valued `align` param attribute.
pub(super) const LL_ALIGN: &str = "align";
/// LLVM spelling of the constant-range `range` param / return attribute.
pub(super) const LL_RANGE: &str = "range";
/// LLVM spelling of the call-site list of vector routines a scalar call may
/// be widened into.
pub(super) const LL_VECTOR_VARIANT: &str = "vector-function-abi-variant";

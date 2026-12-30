//! Member-access / pointer-deref / lvalue lowerings. The
//! directory is named `access_grp/` rather than `access/` to
//! avoid clashing with the `access` module name that callers
//! across the crate already import.

pub mod access;
/// How the three built-in properties (`arr.length`, `string.length`,
/// `string.byteLength`) lower — the transcription of the answer
/// `axle_hir_core::tables::builtin_properties` gives, kept apart from the member-access
/// walk that asks the question.
pub mod builtin_property_lowering;
pub mod lvalue;
mod pointee;
pub mod pointer_ops;
mod range_access;
/// The refusal of a write into a value a `let` keeps, or a `var` holds as a
/// silent copy of a place.
pub mod value_write;

//! Transforms that narrow a `Nullable<T>` to a non-null `T`: the intra-
//! procedural one over a function's locals, its interprocedural half, and the
//! field read that borrows the same proof.

pub(crate) mod local_nullability;
mod param_nullability;
pub mod safe_field_narrow;

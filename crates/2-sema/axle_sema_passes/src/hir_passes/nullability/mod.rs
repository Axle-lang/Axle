//! Transforms that narrow a `Nullable<T>` to a non-null `T`: the intra-
//! procedural one over a function's locals, its interprocedural half, and the
//! field read that borrows the same proof.

mod body_reading;
pub(crate) mod local_nullability;
mod param_nullability;
mod param_slots;
pub mod safe_field_narrow;
#[cfg(test)]
mod test_support;
mod value_needs;

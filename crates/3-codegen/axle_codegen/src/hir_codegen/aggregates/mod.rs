//! Aggregate literal lowering: tuples, `[a, b, c]` arrays, `T[count](value)`
//! repeat-fills, enum constructors and discriminants, `self` and
//! `Namespace::variant` paths.
//!
//! Tuples and `[a, b, c]` arrays alloca in the entry block and load as a basic
//! value; `T[count]` constructors heap-allocate and keep the buffer pointer as
//! the SSA result, so a multi-megabyte array never round-trips a register.

pub(in crate::hir_codegen) mod array;
mod enum_ctor;
mod enum_layout;
mod enum_tag;
mod scoped_path;
mod self_expr;
mod tuple;

pub(super) use array::{
    array_concat, array_init, array_repeat, heap_array_init, ArrayRepeatPlan, BufferLayout,
    InitialContent,
};
pub(super) use enum_ctor::enum_ctor;
pub(in crate::hir_codegen) use enum_layout::{
    variant_payload_struct, VariantPayload, VariantSelector,
};
pub(in crate::hir_codegen) use enum_tag::unwrap_enum_tag;
pub(super) use scoped_path::scoped_path;
pub(super) use self_expr::self_expr;
pub(super) use tuple::{tuple_access, tuple_init};

#[cfg(test)]
mod tests;

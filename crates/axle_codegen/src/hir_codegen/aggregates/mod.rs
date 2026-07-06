//! Aggregate literal lowering — `TupleInit`, `ArrayInit`,
//! `ArrayRepeat`, plus the `This` / `ScopedPath` placeholders.
//!
//! Tuples and `[a, b, c]` arrays alloca in the entry block, populate
//! their slots via GEPs, then load as a basic value. `T[count]` /
//! `T[count](value)` constructors instead heap-allocate via
//! `build_array_malloc` and keep the buffer pointer as the SSA result,
//! so multi-megabyte arrays never round-trip through a register.
//!
//! Split into one file per surface concern:
//!
//! * [`tuple`]         — `(a, b, c)` literals.
//! * [`array`]         — `[a, b, c]` literals + `T[count]` /
//!                       `T[count](value)` repeat-fills (with the
//!                       memset fast path / loop fallback inside).
//! * [`enum_boundary`] — the bare-tag ⟷ enum-wrapper ABI normalisation.
//! * [`this_expr`]     — `this` / `self` receiver read.
//! * [`scoped_path`]   — `Namespace::variant` resolution.

pub(in crate::hir_codegen) mod array;
mod enum_boundary;
mod enum_ctor;
mod enum_layout;
mod scoped_path;
mod this_expr;
mod tuple;

pub(super) use array::{array_init, array_repeat, heap_array_init};
pub(in crate::hir_codegen) use enum_boundary::{
    coerce_enum_boundary, is_user_enum, unwrap_enum_tag,
};
pub(super) use enum_ctor::enum_ctor;
pub(in crate::hir_codegen) use enum_layout::variant_payload_struct;
pub(super) use scoped_path::scoped_path;
pub(super) use this_expr::this_expr;
pub(super) use tuple::{tuple_access, tuple_init};

#[cfg(test)]
mod tests;

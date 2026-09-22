//! Aggregate literal lowering — `TupleInit`, `ArrayInit`,
//! `ArrayRepeat`, plus the `SelfExpr` / `ScopedPath` placeholders.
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
//! * [`enum_tag`] — reading an enum value's discriminant.
//! * [`self_expr`]     — `self` receiver read.
//! * [`scoped_path`]   — `Namespace::variant` resolution.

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
pub(in crate::hir_codegen) use enum_layout::{variant_payload_struct, VariantSelector};
pub(in crate::hir_codegen) use enum_tag::{is_user_enum, unwrap_enum_tag};
pub(super) use scoped_path::scoped_path;
pub(super) use self_expr::self_expr;
pub(super) use tuple::{tuple_access, tuple_init};

#[cfg(test)]
mod tests;

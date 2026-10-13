//! Type-shape checks — a value whose lowering the type model cannot carry.
//!
//! [`aggregate_equality`] (**E0761**) rejects `==` on an aggregate no
//! comparison lowering consumes; [`enum_payload`] checks the payload
//! shapes a tag-keyed teardown can release; [`nullable_repr`] rejects a
//! `T | null` over a resource-owning value type; [`print_args`] (**E0775**)
//! rejects a `print` argument the typed `axle_printf_*` family cannot render.

pub mod aggregate_equality;
pub mod enum_payload;
pub mod nullable_repr;
pub mod print_args;

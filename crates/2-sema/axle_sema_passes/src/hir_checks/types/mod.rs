//! Type-shape checks — a value whose lowering the type model cannot carry.
//!
//! [`aggregate_equality`] (**E0761**) rejects `==` on an aggregate no
//! comparison lowering consumes; [`carried_element_ops`] (**E0804**) refuses a
//! call reaching a library body that compares, hashes or orders such a value; [`enum_payload`] checks the payload
//! shapes a tag-keyed teardown can release; [`nullable_repr`] rejects a
//! `T | null` over a resource-owning value type; [`print_args`] (**E0775**)
//! rejects a `print` argument the typed `axle_printf_*` family cannot render;
//! [`range_check`] (**E0517**, **E0518**) holds a `for … of` iterable to a shape
//! the loop lowers; [`return_type`] holds a returned value to the declared type;
//! [`shared_value_type`] (**E0789**) rejects `share` of a `struct` or `enum` value;
//! [`window_contract`] (**E0820**) refuses a store into a bounded integer that no
//! guard proves inside its window.

pub mod aggregate_equality;
pub mod carried_element_ops;
pub mod enum_payload;
pub mod nullable_repr;
pub mod print_args;
pub mod range_check;
pub mod return_type;
pub mod shared_value_type;
pub mod window_contract;

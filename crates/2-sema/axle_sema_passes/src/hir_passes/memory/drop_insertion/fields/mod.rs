//! Releasing the value a field store displaces: the whole-program plan of which
//! fields are single-owner, and the per-store decision built on it.
//!
//! Entry: a store into a field. Exit: a snapshot of the old value spliced before the
//! store and its release after it, a local offered the release, or the `Decline`
//! that says why the old value is left alone. Beside it, `taken_field` answers
//! which field a `return` takes out of its holder.

mod accessor_views;
#[cfg(test)]
mod array_view_tests;
#[cfg(test)]
mod buffer_field_store_tests;
#[cfg(test)]
mod carried_view_store_tests;
#[cfg(test)]
mod constructor_view_tests;
pub(super) mod decline;
mod disqualifier;
#[cfg(test)]
mod enum_view_tests;
pub(super) mod field_plan;
mod field_release;
pub(super) mod field_store;
#[cfg(test)]
mod inside_view_tests;
#[cfg(test)]
mod literal_field_tests;
#[cfg(test)]
mod literal_view_tests;
mod literal_views;
mod local_views;
#[cfg(test)]
mod match_view_tests;
#[cfg(test)]
mod named_bodies_tests;
#[cfg(test)]
mod object_view_tests;
#[cfg(test)]
mod separate_objects_tests;
mod snapshot;
#[cfg(test)]
mod store_order_tests;
pub(super) mod store_rule;
#[cfg(test)]
mod struct_field_replace_tests;
#[cfg(test)]
mod struct_field_tests;
pub(super) mod taken_field;
#[cfg(test)]
mod taken_field_tests;
mod whole_values;
#[cfg(test)]
mod written_counted_fields_tests;
pub(super) mod written_fields;
#[cfg(test)]
mod written_fields_tests;

#[cfg(test)]
mod nullable_slot_tests;

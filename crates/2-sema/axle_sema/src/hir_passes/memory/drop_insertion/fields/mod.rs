//! Releasing the value a field store displaces: the whole-program plan of which
//! fields are single-owner, and the per-store decision built on it.
//!
//! Entry: a store into a field. Exit: a release spliced before the store, a local
//! offered the release, or the `Decline` that says why the old value is left alone.

pub(super) mod field_plan;
pub(super) mod field_store;

//! What running a function may do to the objects other places hold: store into a
//! field, or release an object somebody still reads.
//!
//! ```text
//! every body ──► FieldWriters ──► CallerReach ──► may_rebind(function, field)
//!                what each one     closed over     may_release_a_holder(function)
//!                does itself       the call graph  releases_a_holder(call)
//! ```
//!
//! Two passes ask. `drop_insertion` asks before it releases what a field held under
//! a view of it; `own_arg_temps` asks before it lends a value somebody else keeps
//! alive.
//!
//! Which way it errs: a body nobody can name may do anything.

mod field_writers;
mod reach;

pub(in crate::hir_passes::memory) use field_writers::FieldWriters;
pub(in crate::hir_passes::memory) use reach::CallerReach;

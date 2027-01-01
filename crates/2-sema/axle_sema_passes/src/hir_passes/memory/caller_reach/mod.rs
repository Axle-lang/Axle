//! What running a function may do to the objects other places hold: store into a
//! field, or release an object somebody still reads.
//!
//! ```text
//! every body ──► FieldWriters ──► CallerReach ──► may_rebind(function, field)
//!                what each one     closed over     may_release_a_holder(function)
//!                does itself       the call graph  releases_a_holder(call)
//!                                        │
//!                    NameLives ──► ViewLife ──► may_rebind_under(function, name, field)
//!                    when each name             may_release_a_holder_under(function, name)
//!                    may be read
//!                        │
//!                        └─────► drop_insertion::bindings::read_past_store
//!                                a name's own value, replaced under a reader
//! ```
//!
//! The field is that of a class, so `may_rebind` speaks of any object of it. A call is
//! given objects, and [`SeparateObjects`] says when none of them leads to the one a view
//! was read out of:
//!
//! ```text
//! every body ──► SoleNames ─────┐
//!                who is alone    ├──► SeparateObjects ──► class_out_of_reach(call, view)
//! every type ──► TypeEdges ─────┘
//! ```
//!
//! Two passes ask. `drop_insertion` asks before it releases what a field held under a
//! view of it, and only for as long as the name of the view is alive; `own_arg_temps`
//! asks before it lends a value somebody else keeps alive.
//!
//! Which way it errs: a body nobody can name may do anything.

mod field_writers;
mod name_lives;
mod reach;
mod separate_objects;
mod sole_names;
mod view_life;

pub(in crate::hir_passes::memory) use field_writers::{FieldPart, FieldWriters, Freed};
pub(in crate::hir_passes::memory) use name_lives::{
    BodySteps, Life, NameLives, NamesLedInto, Step,
};
pub(in crate::hir_passes::memory) use reach::CallerReach;
pub(in crate::hir_passes::memory) use separate_objects::{CallSite, SeparateObjects};
pub(in crate::hir_passes::memory) use view_life::ViewLife;

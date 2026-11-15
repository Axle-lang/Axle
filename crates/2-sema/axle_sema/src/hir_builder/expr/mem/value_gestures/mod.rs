//! `copy a` and `own a` — the two gestures a caller writes over a struct value.
//!
//! | Module | Holds |
//! |---|---|
//! | [`mod@lower`] | the entry point: a gesture becomes a call |
//! | [`functions`] | the per-struct functions, minted once, and the step that writes a copy's body |
//! | [`copy_shape`] | what duplicating a value of each type takes |
//! | [`copy_source`] | the place a duplicate reads: the parameter, a field, an element, a payload |
//! | [`duplicate`] | the duplicate itself, one method per shape |
//! | [`array_copy`] | the walk an array of structs or of objects is copied by |
//! | [`contract`] | the lines that owe a gesture, and the ones that have no use for one |

mod array_copy;
mod contract;
mod copy_shape;
mod copy_source;
mod duplicate;
mod functions;
mod lower;

pub(crate) use contract::{check_arguments, holds_a_resource, names_a_binding, note_whole_read};
pub(crate) use functions::{settle, ValueGestureFns};
pub(crate) use lower::{lower, ValueGesture};

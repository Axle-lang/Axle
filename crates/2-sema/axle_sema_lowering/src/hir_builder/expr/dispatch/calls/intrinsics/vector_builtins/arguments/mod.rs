//! What an argument of a vector builtin must be, and the diagnostic when it is
//! not: `helpers` carries the call record, the arity and operand guards and the
//! recovery nodes; `shape` the scalar, index, buffer and shuffle-mask checks.
//!
//! Entry: the surface call's already-built arguments. Exit: `true` / `false`
//! for the dispatcher to gate HIR construction on, with the diagnostic pushed.

pub(super) mod helpers;
pub(super) mod shape;

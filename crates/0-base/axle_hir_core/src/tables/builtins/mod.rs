//! Single source of truth for builtins — one declarative [`BuiltinSpec`]
//! per builtin.
//!
//! Index in [`BUILTINS`] == numeric value of `BuiltinId`. Append-only:
//! reordering or removing an entry breaks serialised HIR (the id is
//! serialised, not the name). Every lookup — name, id, return type,
//! arity — derives from this one table, so the name array and the
//! `return_type_for` chain cannot drift apart; those lookups live in
//! [`query`], beside the rows rather than among them.

mod query;
mod table;

pub use query::*;
pub use table::*;

#[cfg(test)]
mod tests;

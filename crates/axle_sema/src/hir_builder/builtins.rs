//! Built-in function registry for the HIR builder.
//!
//! The `SymbolTable` has its own builtin list (see
//! [`crate::analyzer::builtins`]), but codegen consumes HIR, and
//! HIR needs a distinct [`BuiltinId`] per built-in name so the
//! `HirCallTarget::Builtin(id)` variant is meaningful. We keep the
//! name list in one place here, allocate sequential ids starting at
//! 0, and expose a lookup.
//!
//! The MVP list mirrors [`crate::analyzer::builtins`] exactly.

use axle_common::abi::fn_name;
use axle_hir::BuiltinId;

/// Return the `BuiltinId` for a given source-level name, or `None`
/// if the name is not a known builtin.
///
/// The order must match the list in [`BUILTIN_NAMES`].
pub fn lookup(name: &str) -> Option<BuiltinId> {
    BUILTIN_NAMES
        .iter()
        .position(|n| *n == name)
        .map(|idx| BuiltinId::new(idx as u32))
}

/// Ordered list of builtin names. The index in this slice is the
/// numeric value of the `BuiltinId`. Adding a new builtin means
/// appending here and downstream consumers will need to handle the
/// new id.
pub const BUILTIN_NAMES: &[&str] = &[
    fn_name::PRINT,
    fn_name::PRINTLN,
    fn_name::EXIT,
    fn_name::SLEEP,
    fn_name::NOW,
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn known_builtins_resolve() {
        assert_eq!(lookup("print"), Some(BuiltinId::new(0)));
        assert_eq!(lookup("println"), Some(BuiltinId::new(1)));
        assert_eq!(lookup("exit"), Some(BuiltinId::new(2)));
        assert_eq!(lookup("sleep"), Some(BuiltinId::new(3)));
        assert_eq!(lookup("now"), Some(BuiltinId::new(4)));
    }

    #[test]
    fn unknown_name_is_none() {
        assert_eq!(lookup("ghost"), None);
        assert_eq!(lookup(""), None);
    }
}

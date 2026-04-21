//! Built-in function registry for the HIR builder.
//!
//! Delegates to [`axle_hir::builtins`] — the canonical single source
//! of truth for the ordered `BUILTIN_NAMES` list (audit D-03). This
//! module keeps the same public API (`lookup`, `BUILTIN_NAMES`) so
//! call-sites in `expr::calls` do not change.

use axle_hir::BuiltinId;

/// Return the `BuiltinId` for a given source-level name, or `None`.
pub fn lookup(name: &str) -> Option<BuiltinId> {
    axle_hir::builtins::id_for(name)
}

/// Ordered list of builtin names (re-exported from `axle_hir::builtins`).
pub use axle_hir::builtins::BUILTIN_NAMES;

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

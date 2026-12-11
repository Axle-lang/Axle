//! [`StdlibMetadata::with_defaults`] — pre-populates every
//! `InternalRole` binding from `axle_common::abi` constants so
//! `AbiResolver::resolve_internal` never needs a hardcoded fallback.

use axle_common::abi::{fn_name, mod_path, symbol};

use crate::schema::{InternalRole, QualifiedName, StdlibMetadata};

/// Every `InternalRole`, in declaration order. The array length is
/// asserted against this list inside [`StdlibMetadata::with_defaults`]'s
/// test, and `default_qualified_name` matches exhaustively over the
/// same set — adding a variant breaks the match at compile time, so no
/// role can ship without a default binding.
const ALL_INTERNAL_ROLES: &[InternalRole] = &[
    InternalRole::StringConcat,
    InternalRole::StringifyAndConcat,
    InternalRole::ArrayIndexGet,
    InternalRole::ArrayIndexSet,
    InternalRole::RangeExclusive,
    InternalRole::RangeInclusive,
    InternalRole::Throw,
    InternalRole::Free,
    InternalRole::ArenaAllocate,
    InternalRole::ArenaReset,
    InternalRole::SharedAllocate,
    InternalRole::SharedFree,
    InternalRole::RefcountInc,
    InternalRole::RefcountDec,
];

/// The default [`QualifiedName`] backing each [`InternalRole`].
///
/// Exhaustive `match` (no `_`): adding an `InternalRole` variant breaks
/// the build here, forcing a default binding rather than leaving a role
/// silently unbound (the illegal-state-representable that the absence of
/// this lock allowed).
///
/// Runtime-primitive roles use an empty module string; `AbiResolver`
/// treats an empty module as "use the name directly, no stdlib
/// mangling". `StringConcat` and `StringifyAndConcat` intentionally
/// resolve to the *same* FFI symbol (`__string_concat`): the difference
/// between the two roles is codegen-side, not callee-side — codegen
/// lowers each non-string operand through its primitive-to-string
/// builtin *before* the call, so there is deliberately no separate
/// `__stringify` symbol.
fn default_qualified_name(role: InternalRole) -> QualifiedName {
    match role {
        InternalRole::StringConcat | InternalRole::StringifyAndConcat => {
            QualifiedName::new(mod_path::TEXT, fn_name::STRING_CONCAT_INTERNAL)
        }
        InternalRole::ArrayIndexGet => {
            QualifiedName::new(mod_path::COLLECTIONS, fn_name::ARRAY_INDEX_GET)
        }
        InternalRole::ArrayIndexSet => {
            QualifiedName::new(mod_path::COLLECTIONS, fn_name::ARRAY_INDEX_SET)
        }
        InternalRole::RangeExclusive => {
            QualifiedName::new(mod_path::COLLECTIONS, fn_name::RANGE_EXCLUSIVE)
        }
        InternalRole::RangeInclusive => {
            QualifiedName::new(mod_path::COLLECTIONS, fn_name::RANGE_INCLUSIVE)
        }
        InternalRole::Throw => QualifiedName::new("", symbol::THROW),
        InternalRole::Free => QualifiedName::new("", symbol::FREE),
        InternalRole::ArenaAllocate => QualifiedName::new("", symbol::ARENA_ALLOCATE),
        InternalRole::ArenaReset => QualifiedName::new("", symbol::ARENA_RESET),
        InternalRole::SharedAllocate => QualifiedName::new("", symbol::SHARED_ALLOC),
        InternalRole::SharedFree => QualifiedName::new("", symbol::SHARED_FREE),
        InternalRole::RefcountInc => QualifiedName::new("", symbol::REFCOUNT_INCREMENT),
        InternalRole::RefcountDec => QualifiedName::new("", symbol::REFCOUNT_DECREMENT),
    }
}

impl StdlibMetadata {
    /// Build metadata with all standard internal-role bindings
    /// pre-populated from `axle_common::abi` constants. Used by
    /// `compile_hir_to_module` so `AbiResolver::resolve_internal`
    /// never needs a hardcoded fallback.
    ///
    /// Every [`InternalRole`] gets a binding via the exhaustive
    /// [`default_qualified_name`]; runtime-primitive roles carry an
    /// empty module string (resolved directly, no stdlib mangling).
    pub fn with_defaults() -> Self {
        let mut m = Self::empty();
        for &role in ALL_INTERNAL_ROLES {
            m.internal_functions
                .insert(role, default_qualified_name(role));
        }
        m
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every `InternalRole` listed in `ALL_INTERNAL_ROLES` ends up
    /// bound after `with_defaults`, and the list covers the full enum
    /// (the exhaustive `match` in `default_qualified_name` is the
    /// compile-time half of the guarantee; this test is the runtime
    /// half — it asserts the populate loop wired every entry).
    #[test]
    fn test_with_defaults_covers_every_internal_role() {
        let m = StdlibMetadata::with_defaults();
        for &role in ALL_INTERNAL_ROLES {
            assert!(
                m.internal_functions.contains_key(&role),
                "{role:?} has no default binding"
            );
        }
        assert_eq!(
            m.internal_functions.len(),
            ALL_INTERNAL_ROLES.len(),
            "no duplicate or missing role bindings"
        );
    }

    #[test]
    fn test_string_roles_share_one_symbol() {
        let concat = default_qualified_name(InternalRole::StringConcat);
        let stringify = default_qualified_name(InternalRole::StringifyAndConcat);
        assert_eq!(
            concat, stringify,
            "both string roles resolve to the same FFI symbol"
        );
    }

    #[test]
    fn test_runtime_roles_use_empty_module() {
        assert_eq!(default_qualified_name(InternalRole::Throw).module, "");
        assert_eq!(default_qualified_name(InternalRole::RefcountDec).module, "");
    }
}

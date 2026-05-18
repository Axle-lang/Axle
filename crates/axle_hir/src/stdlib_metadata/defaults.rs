//! [`StdlibMetadata::with_defaults`] — pre-populates every
//! `InternalRole` binding from `axle_common::abi` constants so
//! `AbiResolver::resolve_internal` never needs a hardcoded fallback.

use super::types::{InternalRole, QualifiedName, StdlibMetadata};
use axle_common::abi::{fn_name, mod_path, symbol};

impl StdlibMetadata {
    /// Build metadata with all standard internal-role bindings
    /// pre-populated from `axle_common::abi` constants. Used by
    /// `compile_hir_to_module` so `AbiResolver::resolve_internal`
    /// never needs a hardcoded fallback.
    ///
    /// Runtime-primitive roles (Throw, Free, …) are stored with
    /// an empty module string; `AbiResolver` treats an empty module
    /// as "use the name directly, no stdlib mangling".
    pub fn with_defaults() -> Self {
        let mut m = Self::empty();
        // Stdlib roles — resolved via stdlib_symbol::mangle(module, name).
        //
        // `StringConcat` and `StringifyAndConcat` intentionally
        // resolve to the *same* FFI symbol (`__string_concat`): the
        // difference between the two roles is codegen-side, not
        // callee-side. For `StringifyAndConcat`, codegen lowers each
        // non-string operand through its primitive-to-string builtin
        // *before* the call, so the callee always receives two
        // already-stringified operands — there is deliberately no
        // separate `__stringify` symbol.
        let stdlib_roles: &[(InternalRole, &str, &str)] = &[
            (
                InternalRole::StringConcat,
                mod_path::TEXT,
                fn_name::STRING_CONCAT_INTERNAL,
            ),
            (
                InternalRole::StringifyAndConcat,
                mod_path::TEXT,
                fn_name::STRING_CONCAT_INTERNAL,
            ),
            (
                InternalRole::SpawnTask,
                mod_path::CONCURRENT,
                fn_name::SPAWN_TASK_INTERNAL,
            ),
            (
                InternalRole::MakeAsyncFuture,
                mod_path::CONCURRENT,
                fn_name::SPAWN_TASK_INTERNAL,
            ),
            (
                InternalRole::AwaitFuture,
                mod_path::CONCURRENT,
                fn_name::FUTURE_GET_INTERNAL,
            ),
            (
                InternalRole::FutureGet,
                mod_path::CONCURRENT,
                fn_name::FUTURE_GET_INTERNAL,
            ),
            (
                InternalRole::ArrayIndexGet,
                mod_path::COLLECTIONS,
                fn_name::ARRAY_INDEX_GET,
            ),
            (
                InternalRole::ArrayIndexSet,
                mod_path::COLLECTIONS,
                fn_name::ARRAY_INDEX_SET,
            ),
            (
                InternalRole::RangeExclusive,
                mod_path::COLLECTIONS,
                fn_name::RANGE_EXCLUSIVE,
            ),
            (
                InternalRole::RangeInclusive,
                mod_path::COLLECTIONS,
                fn_name::RANGE_INCLUSIVE,
            ),
        ];
        for (role, module, name) in stdlib_roles {
            m.internal_functions
                .insert(*role, QualifiedName::new(*module, *name));
        }
        // Runtime-primitive roles — empty module signals "direct symbol, no mangle".
        let runtime_roles: &[(InternalRole, &str)] = &[
            (InternalRole::Throw, symbol::THROW),
            (InternalRole::Free, symbol::FREE),
            (InternalRole::ArenaAllocate, symbol::ARENA_ALLOCATE),
            (InternalRole::ArenaReset, symbol::ARENA_RESET),
            (InternalRole::SharedAllocate, symbol::SHARED_ALLOC),
            (InternalRole::SharedFree, symbol::SHARED_FREE),
            (InternalRole::RefcountInc, symbol::REFCOUNT_INCREMENT),
            (InternalRole::RefcountDec, symbol::REFCOUNT_DECREMENT),
        ];
        for (role, sym) in runtime_roles {
            m.internal_functions
                .insert(*role, QualifiedName::new("", *sym));
        }
        m
    }
}

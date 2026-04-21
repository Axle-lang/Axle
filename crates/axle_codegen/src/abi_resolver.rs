//! Dynamic ABI resolution — routes compiler-internal roles and runtime
//! function keys to their actual LLVM symbol names.
//!
//! Audit V3 Phase 4. Every role must be registered in
//! `StdlibMetadata::internal_functions` (use `StdlibMetadata::with_defaults()`
//! for the standard bindings). `AbiResolver::resolve_internal` performs a pure
//! lookup with no hardcoded fallback — an unregistered role is an error.
//!
//! `resolve_runtime` maps `axle_common::abi::fn_name` keys to the
//! corresponding `axle_common::abi::symbol` constants; it also has no
//! implicit defaults beyond the constants in `axle_common`.

use axle_common::abi::{fn_name, mod_path, stdlib_symbol, symbol};
use axle_hir::stdlib_metadata::{InternalRole, StdlibMetadata};

use crate::error::CodegenError;

/// Thin resolver that wraps a `StdlibMetadata` reference and maps
/// `InternalRole` / runtime-key strings to LLVM symbol names.
pub struct AbiResolver<'a> {
    meta: &'a StdlibMetadata,
}

impl<'a> AbiResolver<'a> {
    pub fn new(meta: &'a StdlibMetadata) -> Self {
        Self { meta }
    }

    /// Map a compiler-internal role to its LLVM symbol name.
    ///
    /// The `QualifiedName` stored in `StdlibMetadata::internal_functions`
    /// drives the resolution:
    /// - non-empty module → `stdlib_symbol::mangle(module, name)` (stdlib FFI)
    /// - empty module     → `name` used verbatim (direct runtime symbol)
    ///
    /// Returns `Err` if the role has no entry — callers must initialise
    /// `HirCodegen` with `StdlibMetadata::with_defaults()` or a fully
    /// populated custom metadata.
    pub fn resolve_internal(&self, role: InternalRole) -> Result<String, CodegenError> {
        let qn = self.meta.internal_functions.get(&role).ok_or_else(|| {
            CodegenError::Internal {
                message: format!(
                    "no binding for {:?} in StdlibMetadata::internal_functions \
                     — initialise HirCodegen with StdlibMetadata::with_defaults()",
                    role
                ),
            }
        })?;
        if qn.module.is_empty() {
            Ok(qn.name.clone())
        } else {
            Ok(stdlib_symbol::mangle(&qn.module, &qn.name))
        }
    }

    /// Map a runtime function key (one of the `axle_common::abi::fn_name`
    /// constants) to its LLVM symbol name. Stdlib system functions go
    /// through `stdlib_symbol::mangle`; core runtime primitives use the
    /// `axle_common::abi::symbol` constants directly.
    pub fn resolve_runtime(&self, key: &str) -> String {
        match key {
            fn_name::THROW | fn_name::AXLE_THROW => symbol::THROW.to_string(),
            fn_name::FREE => symbol::FREE.to_string(),
            fn_name::MALLOC => symbol::MALLOC.to_string(),
            fn_name::ARENA_ALLOCATE => symbol::ARENA_ALLOCATE.to_string(),
            fn_name::ARENA_RESET => symbol::ARENA_RESET.to_string(),
            fn_name::REFCOUNT_INCREMENT => symbol::REFCOUNT_INCREMENT.to_string(),
            fn_name::REFCOUNT_DECREMENT => symbol::REFCOUNT_DECREMENT.to_string(),
            fn_name::SHARED_ALLOC => symbol::SHARED_ALLOC.to_string(),
            fn_name::SHARED_FREE => symbol::SHARED_FREE.to_string(),
            fn_name::EXIT => stdlib_symbol::mangle(mod_path::SYSTEM, fn_name::EXIT),
            fn_name::SLEEP => stdlib_symbol::mangle(mod_path::SYSTEM, fn_name::SLEEP),
            fn_name::NOW => stdlib_symbol::mangle(mod_path::SYSTEM, fn_name::NOW),
            other => other.to_string(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axle_hir::stdlib_metadata::{QualifiedName, StdlibMetadata};

    #[test]
    fn string_concat_resolves_from_defaults() {
        let meta = StdlibMetadata::with_defaults();
        let resolver = AbiResolver::new(&meta);
        let name = resolver
            .resolve_internal(InternalRole::StringConcat)
            .unwrap();
        assert_eq!(name, "__axle_stdlib_io___string_concat");
    }

    #[test]
    fn string_concat_honours_metadata_override() {
        let mut meta = StdlibMetadata::with_defaults();
        meta.internal_functions.insert(
            InternalRole::StringConcat,
            QualifiedName::new("std/strings", "__str_add"),
        );
        let resolver = AbiResolver::new(&meta);
        let name = resolver
            .resolve_internal(InternalRole::StringConcat)
            .unwrap();
        assert_eq!(name, "__axle_stdlib_strings___str_add");
    }

    #[test]
    fn resolve_internal_errors_on_empty_metadata() {
        let meta = StdlibMetadata::empty();
        let resolver = AbiResolver::new(&meta);
        assert!(
            resolver.resolve_internal(InternalRole::StringConcat).is_err(),
            "empty metadata must return Err for unregistered role"
        );
    }

    #[test]
    fn runtime_primitive_roles_return_direct_symbol() {
        let meta = StdlibMetadata::with_defaults();
        let r = AbiResolver::new(&meta);
        assert_eq!(r.resolve_internal(InternalRole::Throw).unwrap(), "__axle_throw");
        assert_eq!(r.resolve_internal(InternalRole::Free).unwrap(), "free");
        assert_eq!(
            r.resolve_internal(InternalRole::ArenaAllocate).unwrap(),
            "axle_arena_allocate"
        );
    }

    #[test]
    fn resolve_runtime_throw_returns_axle_symbol() {
        let meta = StdlibMetadata::empty();
        let resolver = AbiResolver::new(&meta);
        assert_eq!(resolver.resolve_runtime(fn_name::THROW), "__axle_throw");
        assert_eq!(resolver.resolve_runtime(fn_name::AXLE_THROW), "__axle_throw");
    }

    #[test]
    fn resolve_runtime_exit_mangles_stdlib_system() {
        let meta = StdlibMetadata::empty();
        let resolver = AbiResolver::new(&meta);
        assert_eq!(
            resolver.resolve_runtime(fn_name::EXIT),
            "__axle_stdlib_system_exit"
        );
    }

    #[test]
    fn all_defaults_resolve_without_error() {
        let meta = StdlibMetadata::with_defaults();
        let r = AbiResolver::new(&meta);
        for role in [
            InternalRole::StringConcat,
            InternalRole::StringifyAndConcat,
            InternalRole::SpawnTask,
            InternalRole::MakeAsyncFuture,
            InternalRole::AwaitFuture,
            InternalRole::FutureGet,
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
        ] {
            assert!(r.resolve_internal(role).is_ok(), "{:?} must resolve", role);
        }
    }
}

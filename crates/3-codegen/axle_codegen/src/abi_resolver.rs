//! Dynamic ABI resolution — routes compiler-internal roles and runtime
//! function keys to their actual LLVM symbol names.
//!
//! Every role must be registered in
//! `StdlibMetadata::internal_functions` (use
//! `StdlibMetadata::with_defaults()` for the standard bindings).
//! `AbiResolver::resolve_internal` performs a pure lookup with no
//! hardcoded fallback — an unregistered role is an error.
//!
//! [`runtime_symbol`] maps an `axle_common::abi::fn_name` key to its
//! `axle_common::abi::symbol` constant by reading the row `abi::runtime_fn`
//! holds for it. It is a free function and not a resolver method because the
//! answer depends on nothing a build carries.
//!
//! ## Which path is canonical
//!
//! Three mechanisms reach a runtime symbol, each for a distinct caller
//! shape — they are not interchangeable:
//!
//! * **`resolve_internal`** — for a role *stamped in metadata*
//!   (`InternalRole`), where the binding may be overridden per build
//!   (stdlib FFI vs bare runtime). This is the only path that consults
//!   `StdlibMetadata`.
//! * **[`runtime_symbol`]** — for a caller holding a *key* rather than a
//!   symbol, because which symbol it wants is decided at emission: the
//!   allocation tier picks `free` against `__axle_runtime_huge_free`, and a
//!   program with no `Weak<T>` picks `axle_shared_dealloc` against
//!   `axle_shared_free`. `alloc/{tier_resolver,refcount,array_free,
//!   transitions,heap}.rs` are the sites that decide that way.
//! * **Direct `symbol::*` into `RuntimeCall::new`** — the canonical path
//!   for a call site that names one *fixed* primitive at compile time
//!   (`arena_scope.rs` → `symbol::ARENA_RESET_TO_MARK`, `main_prologue.rs` →
//!   `symbol::SIMD_INIT`, …). Prefer this whenever the symbol is a
//!   compile-time constant: it skips the resolver entirely.
//!
//! Symbols with *double membership* (`Throw` / `Free` / `ArenaAllocate` /
//! `ArenaReset` exist both as an `InternalRole` and as a `fn_name` key) all
//! bottom out in the same `axle_common::abi` constant, so the paths cannot
//! spell the symbol differently — but a call site picks by *what it holds* (a
//! role → `resolve_internal`; a key → [`runtime_symbol`]; a compile-time
//! symbol → direct), rather than resolving the same fact twice.

use axle_common::abi::{runtime_fn, stdlib_symbol};
use axle_hir::stdlib_metadata::{InternalRole, StdlibMetadata};

use crate::error::{internal_err, msg, CodegenError};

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
    /// `ProgramCodegen` with `StdlibMetadata::with_defaults()` or a fully
    /// populated custom metadata.
    pub fn resolve_internal(&self, role: InternalRole) -> Result<String, CodegenError> {
        let qn = self
            .meta
            .internal_functions
            .get(&role)
            .ok_or_else(|| internal_err(msg::no_abi_binding(role)))?;
        if qn.module.is_empty() {
            Ok(qn.name.clone())
        } else {
            Ok(stdlib_symbol::mangle(&qn.module, &qn.name))
        }
    }
}

/// The LLVM symbol a runtime key names, read off the row `abi::runtime_fn`
/// holds for it.
///
/// Not a method: the answer depends on nothing a build carries. What a build
/// *can* override is a role, and goes through [`AbiResolver::resolve_internal`].
///
/// # Errors
/// `msg::unknown_runtime_key` for a key with no row — a typo in `fn_name::*`
/// would otherwise reach the linker as an unresolved symbol.
pub fn runtime_symbol(key: &str) -> Result<&'static str, CodegenError> {
    runtime_fn::resolve_symbol(key).ok_or_else(|| internal_err(msg::unknown_runtime_key(key)))
}

#[cfg(test)]
mod tests {
    use axle_common::abi::fn_name;
    use axle_hir::stdlib_metadata::{QualifiedName, StdlibMetadata};

    use super::*;

    /// Every keyed row answers with the symbol it names. A second copy of the
    /// pairing is what this replaces, and a copy is only ever as true as the
    /// last edit that remembered it: the sweep caught `exit` answering
    /// `__axle_stdlib_sys_exit` while its row said `__axle_exit`.
    #[test]
    fn test_runtime_symbol_answers_every_keyed_row_with_its_own_symbol() {
        let mut keyed = 0;
        for def in runtime_fn::RUNTIME_FUNCTIONS {
            let Some(key) = def.axle_name else { continue };
            keyed += 1;
            let resolved = runtime_symbol(key).expect("a keyed row's key resolves");
            assert_eq!(
                resolved, def.llvm_symbol,
                "key `{key}` does not answer its own row's symbol"
            );
        }
        assert!(
            keyed > 20,
            "the sweep compared almost nothing: {keyed} rows"
        );
    }

    /// A key no row declares is refused rather than passed through: a typo
    /// would otherwise reach the linker as an unresolved symbol.
    #[test]
    fn test_runtime_symbol_refuses_a_key_no_row_declares() {
        assert!(runtime_symbol("not_a_runtime_key").is_err());
        assert!(runtime_symbol("").is_err());
    }

    #[test]
    fn string_concat_resolves_from_defaults() {
        let meta = StdlibMetadata::with_defaults();
        let resolver = AbiResolver::new(&meta);
        let name = resolver
            .resolve_internal(InternalRole::StringConcat)
            .unwrap();
        assert_eq!(name, "__axle_stdlib_text___string_concat");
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
            resolver
                .resolve_internal(InternalRole::StringConcat)
                .is_err(),
            "empty metadata must return Err for unregistered role"
        );
    }

    #[test]
    fn runtime_primitive_roles_return_direct_symbol() {
        let meta = StdlibMetadata::with_defaults();
        let r = AbiResolver::new(&meta);
        assert_eq!(
            r.resolve_internal(InternalRole::Throw).unwrap(),
            "__axle_throw"
        );
        assert_eq!(r.resolve_internal(InternalRole::Free).unwrap(), "free");
        assert_eq!(
            r.resolve_internal(InternalRole::ArenaAllocate).unwrap(),
            "axle_arena_allocate"
        );
    }

    /// The two paths that reach one symbol agree on it. `Throw` is both an
    /// overridable role and a key, and a build that spelled them differently
    /// would throw through one symbol and catch through another.
    #[test]
    fn test_the_role_and_the_key_reach_one_throw_symbol() {
        let meta = StdlibMetadata::with_defaults();
        let resolver = AbiResolver::new(&meta);
        assert_eq!(
            resolver.resolve_internal(InternalRole::Throw).unwrap(),
            runtime_symbol(fn_name::THROW).unwrap()
        );
    }

    #[test]
    fn all_defaults_resolve_without_error() {
        let meta = StdlibMetadata::with_defaults();
        let r = AbiResolver::new(&meta);
        for role in [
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
        ] {
            assert!(r.resolve_internal(role).is_ok(), "{:?} must resolve", role);
        }
    }
}

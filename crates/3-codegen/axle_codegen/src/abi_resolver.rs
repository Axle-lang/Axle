//! Dynamic ABI resolution — routes compiler-internal roles and runtime
//! function keys to their actual LLVM symbol names.
//!
//! Three doors reach the same `axle_common::abi` constant, and a site picks by
//! *what it holds*, never by resolving one fact twice (CONV-005):
//!
//! - [`AbiResolver::resolve_internal`] — the caller holds an [`InternalRole`]
//!   and the resolver consults `StdlibMetadata`, because a *build* may rebind
//!   that role (stdlib FFI vs bare runtime). An unregistered role is a typed
//!   error, never a hardcoded fallback.
//! - [`runtime_symbol`] — the caller holds a runtime *key*: which symbol it
//!   wants is decided at emission, so the answer depends on nothing a build
//!   carries and a free function reading the `abi::runtime_fn` row is enough.
//!   The allocation tier picks `free` against `__axle_runtime_huge_free`, and a
//!   program with no `Weak<T>` picks `axle_shared_dealloc` against
//!   `axle_shared_free`; `alloc/{tier_resolver,refcount,array_free,transitions,
//!   heap}.rs` are the sites that decide that way.
//! - a `symbol::*` constant directly — the site names one fixed primitive at
//!   compile time and skips the resolver entirely (`alloc/arena_inline.rs` →
//!   `symbol::ARENA_RESET_TO_MARK`, `main_prologue.rs` → `symbol::SIMD_INIT`).
//!   Prefer this whenever the symbol is a constant.
//!
//! Symbols with *double membership* (`Throw` / `Free` / `ArenaAllocate` /
//! `ArenaReset` exist both as an [`InternalRole`] and as a `fn_name` key) all
//! bottom out in the same `axle_common::abi` constant, so the doors cannot
//! spell the symbol differently.
//!
//! Splitting the roles this way keeps a rename a single edit in
//! `axle_common::abi`: no branch here spells a symbol the table already owns,
//! and a missing row is a compile error rather than a silently unlinked call.

use axle_common::abi::{runtime_fn, stdlib_symbol};
use axle_hir::stdlib_metadata::{InternalRole, StdlibMetadata};

use crate::error::{internal_err, msg, CodegenError};

/// Thin resolver that wraps a [`StdlibMetadata`] reference and maps
/// [`InternalRole`] / runtime-key strings to LLVM symbol names.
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
    /// `ProgramCodegen` with [`StdlibMetadata::with_defaults()`] or a fully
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

    /// A role bound to a name with no module is a direct runtime symbol, so it
    /// answers the name as written; mangling it would prefix a stdlib path onto
    /// a symbol the runtime defines unqualified.
    #[test]
    fn test_resolve_internal_empty_module_answers_the_name_verbatim() {
        let mut meta = StdlibMetadata::with_defaults();
        meta.internal_functions.insert(
            InternalRole::StringConcat,
            QualifiedName::new("", "__direct_concat"),
        );
        let resolver = AbiResolver::new(&meta);
        assert_eq!(
            resolver
                .resolve_internal(InternalRole::StringConcat)
                .unwrap(),
            "__direct_concat"
        );
    }
}

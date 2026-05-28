//! Bare-name callable resolution — turns an identifier into a
//! [`CallableResolution`] by cascading through builtins, top-level
//! user functions, and `use`-aliased imports.

use super::lower_ctx::LowerCtx;
use axle_common::abi::fn_name;
use axle_hir::{BuiltinId, FunctionId};

/// Result of [`LowerCtx::resolve_callable`]. Spelt as a typed enum
/// so the call-site `match` exhaustiveness check catches a
/// regression that forgets a path (e.g. silently routing an
/// `OpaqueImport` to the same arm as `Unknown`).
#[derive(Debug, Clone, Copy)]
pub(crate) enum CallableResolution {
    /// Compiler builtin (`exit`, `sleep`, …).
    Builtin(BuiltinId),
    /// Top-level user function or `Class::method` mangled name.
    Function(FunctionId),
    /// `use` brought a non-stdlib symbol into scope; codegen will
    /// surface this as `HirCallTarget::Import` and the linker
    /// stitches in the real binding.
    OpaqueImport,
    /// Name doesn't resolve anywhere — caller emits E0002.
    Unknown,
}

impl LowerCtx {
    /// Resolve a bare callable name to one of four outcomes —
    /// builtin / user fn / opaque (non-stdlib) import / unknown.
    /// Centralises the lookup-cascade.
    pub(crate) fn resolve_callable(&self, name: &str) -> CallableResolution {
        if let Some(bid) = self.bare_callable_builtin(name) {
            return CallableResolution::Builtin(bid);
        }
        if let Some(fid) = self.naming.ids.lookup_function(name) {
            return CallableResolution::Function(fid);
        }
        if let Some(orig) = self.naming.ids.lookup_import(name) {
            if let Some(bid) = self.bare_callable_builtin(orig) {
                return CallableResolution::Builtin(bid);
            }
            if let Some(fid) = self.naming.ids.lookup_function(orig) {
                return CallableResolution::Function(fid);
            }
            return CallableResolution::OpaqueImport;
        }
        CallableResolution::Unknown
    }

    /// Thin wrapper — `BUILTIN_NAMES` only carries genuinely free
    /// builtins. Class-method dispatches use `__`-prefixed ids
    /// reachable only via [`axle_hir::builtins::id_for_method`].
    fn bare_callable_builtin(&self, name: &str) -> Option<BuiltinId> {
        axle_hir::builtins::id_for(name)
    }

    /// Flip [`HirProgram::uses_hash_key`] if `bid` resolves to the
    /// `__hash_key` builtin. Called from every site that emits
    /// `HirCallTarget::Builtin(_)` so codegen's
    /// `emit_hash_seed_init` knows whether the `@axle_hash_seed`
    /// global is actually consumed.
    pub(crate) fn note_builtin_usage(&mut self, bid: BuiltinId) {
        if axle_hir::builtins::name_for(bid) == Some(fn_name::HASH_KEY) {
            self.program.uses_hash_key = true;
        }
    }
}

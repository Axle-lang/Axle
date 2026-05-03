//! Bare-name callable resolution — turns an identifier into a
//! [`CallableResolution`] by cascading through builtins, top-level
//! user functions, and `use`-aliased imports.

use super::lower_ctx::LowerCtx;
use axle_hir::{BuiltinId, FunctionId};

/// Result of [`LowerCtx::resolve_callable`]. Spelt as a typed enum
/// so the call-site `match` exhaustiveness check catches a
/// regression that forgets a path (e.g. silently routing an
/// `OpaqueImport` to the same arm as `Unknown`).
#[derive(Debug, Clone, Copy)]
pub enum CallableResolution {
    /// Compiler builtin (`println`, `exit`, …).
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
    ///
    /// Order:
    ///   1. Compiler builtin (`println`, `exit`, …) — they bypass
    ///      user shadowing intentionally.
    ///   2. Top-level user function (free or `Class::method`
    ///      mangled name).
    ///   3. `use` alias — recurse on the original name.
    ///   4. Otherwise: `Unknown`.
    pub fn resolve_callable(&self, name: &str) -> CallableResolution {
        if let Some(bid) = axle_hir::builtins::id_for(name) {
            return CallableResolution::Builtin(bid);
        }
        if let Some(fid) = self.naming.ids.lookup_function(name) {
            return CallableResolution::Function(fid);
        }
        if let Some(orig) = self.naming.ids.lookup_import(name) {
            if let Some(bid) = axle_hir::builtins::id_for(orig) {
                return CallableResolution::Builtin(bid);
            }
            if let Some(fid) = self.naming.ids.lookup_function(orig) {
                return CallableResolution::Function(fid);
            }
            return CallableResolution::OpaqueImport;
        }
        CallableResolution::Unknown
    }
}

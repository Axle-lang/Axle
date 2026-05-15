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
    pub fn resolve_callable(&self, name: &str) -> CallableResolution {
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

    /// Like [`axle_hir::builtins::id_for`] but hides any name
    /// that's owned by a `[builtin_classes]` entry — owned means
    /// the class declares a method with that name in the stdlib
    /// metadata. Such builtins are only callable via
    /// `Class.method(args)` ; bare-name calls (`println(x)`)
    /// surface as `E0002 undefined variable`. Driven entirely
    /// from the prelude / metadata — no class names hardcoded
    /// here.
    fn bare_callable_builtin(&self, name: &str) -> Option<BuiltinId> {
        let id = axle_hir::builtins::id_for(name)?;
        for (class_name, module_path) in &self.stdlib_meta.prelude.builtin_classes {
            if let Some(class) = self.stdlib_meta.lookup_class(module_path, class_name) {
                if class.methods.iter().any(|m| m == name) {
                    return None;
                }
            }
        }
        Some(id)
    }
}

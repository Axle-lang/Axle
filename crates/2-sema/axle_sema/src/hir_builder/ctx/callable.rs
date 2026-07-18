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
#[derive(Debug, Clone)]
pub(crate) enum CallableResolution {
    /// Compiler builtin (`exit`, `sleep`, …).
    Builtin(BuiltinId),
    /// Top-level user function or `Class::method` mangled name.
    Function(FunctionId),
    /// `use` brought a non-stdlib symbol into scope; codegen will
    /// surface this as `HirCallTarget::Import` and the linker
    /// stitches in the real binding.
    OpaqueImport,
    /// `use …::method;` imported a name that exists only as a class
    /// method (discovered in stdlib metadata), so a bare call can't
    /// resolve it. Carries the owning class for a `Class::method` hint.
    MethodImport { class: String, method: String },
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
            // A class-method name that maps to a codegen builtin
            // (`Console::println` / `print` → the `__print*` family):
            // resolve the bare-imported alias to that builtin so
            // `use std::io::println; println(…)` actually dispatches.
            if let Some(bid) = axle_hir::builtins::id_for_method(orig) {
                return CallableResolution::Builtin(bid);
            }
            // The alias resolves to nothing free-callable. If the name is a
            // stdlib *method* (`Class::method`) with no builtin, the bare
            // import is a misuse — surface it as an error rather than a
            // silent opaque import that codegen types as `void`. A name
            // found nowhere in the stdlib stays an opaque (link-time) import.
            if let Some(class) = self.stdlib_method_home(orig) {
                return CallableResolution::MethodImport {
                    class,
                    method: orig.to_string(),
                };
            }
            return CallableResolution::OpaqueImport;
        }
        CallableResolution::Unknown
    }

    /// The owning class of a stdlib *method* named `name`, or `None` when
    /// `name` is not a method of any stdlib class. Read straight off the
    /// metadata's per-class method lists, so it tracks the stdlib surface
    /// with no hard-coded class or method names.
    ///
    /// This is a linear scan over every stdlib module's classes' method
    /// lists, run only on the cold path — a bare-import alias that resolves
    /// to neither a free fn nor a builtin. If it ever shows up hot (e.g.
    /// under LSP completion), replace it with a `method_name → class` index
    /// built once in `stdlib_meta`.
    fn stdlib_method_home(&self, name: &str) -> Option<String> {
        self.stdlib_meta
            .modules
            .iter()
            .flat_map(|m| &m.hir.classes)
            .find(|c| c.methods.iter().any(|m| m == name))
            .map(|c| c.name.clone())
    }

    /// Thin wrapper — the `BUILTINS` table only carries genuinely free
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

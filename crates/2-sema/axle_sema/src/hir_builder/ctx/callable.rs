//! Bare-name callable resolution — turns an identifier into a
//! [`CallableResolution`] by cascading through builtins, top-level
//! user functions, and `use`-aliased imports.

use axle_hir::{BuiltinId, FunctionId};

use super::lower_ctx::LowerCtx;

/// Result of [`LowerCtx::resolve_callable`]. Spelt as a typed enum so the
/// call-site `match` exhaustiveness check catches a regression that forgets a
/// path.
#[derive(Debug, Clone)]
pub(crate) enum CallableResolution {
    /// Compiler builtin (`exit`, `sleep`, …).
    Builtin(BuiltinId),
    /// Top-level user function or `Class::method` mangled name.
    Function(FunctionId),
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
        // The internal `__`-prefixed spelling first, and only that one: it is
        // reserved (`resolve_identifier_target` rejects a user call naming it),
        // so nothing of the author's can compete for it.
        if let Some(bid) = axle_hir::builtins::id_for(name) {
            return CallableResolution::Builtin(bid);
        }
        // A user's own function outranks a **bare prelude** builtin of the same
        // name. `fn println(x : i32)` used to declare a body nothing called: the
        // prelude answered first and the author's body was dead code, silently.
        // Class methods, locals and imports were never shadowed this way — only
        // a top-level function — so the surprise was not even consistent.
        // Deciding it the other way (rejecting the declaration) would forbid a
        // legitimate `println`; silence is the only option to rule out.
        if let Some(fid) = self.naming.ids.lookup_function(name) {
            return CallableResolution::Function(fid);
        }
        if let Some(bid) = axle_hir::builtins::bare_prelude_id_for(name) {
            return CallableResolution::Builtin(bid);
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
            // The alias resolves to nothing free-callable. A stdlib *method*
            // (`Class::method`) imported as if it were a free function is a
            // distinct mistake and gets its own words — the author found the
            // right module, and the fix is `Class::method(...)` at the call
            // site. Anything else is a name that resolves nowhere, and it is
            // reported as one. Binding it as a deferred link-time import
            // instead defers nothing: there is no later resolver, so `check`
            // passes and the build fails on a target codegen cannot lower.
            if let Some(class) = self.stdlib_method_home(orig) {
                return CallableResolution::MethodImport {
                    class,
                    method: orig.to_string(),
                };
            }
            return CallableResolution::Unknown;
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

    /// A name resolves to a builtin two ways: its raw `__`-prefixed spelling
    /// (stdlib-internal callers only — user code naming `__println` directly is
    /// rejected upstream in `resolve_identifier_target`), or its bare prelude
    /// name (`print`, `println`, `eprint`, `eprintln` —
    /// [`axle_hir::builtins::bare_prelude_id_for`]). Every other builtin
    /// (`abs`, `hash_key`, `compare`, …) is reachable only through its
    /// class-method dispatch (`id_for_method`), never as a free-standing call.
    ///
    /// Used for an **import alias**'s target only. A bare name goes through
    /// [`Self::resolve_callable`]'s cascade instead, where a user's own
    /// function outranks the prelude — the opposite order, and deliberately:
    /// `use std::io::println as p;` names the library's one, so the alias
    /// resolves to it whatever the author also declared.
    fn bare_callable_builtin(&self, name: &str) -> Option<BuiltinId> {
        axle_hir::builtins::id_for(name).or_else(|| axle_hir::builtins::bare_prelude_id_for(name))
    }
}

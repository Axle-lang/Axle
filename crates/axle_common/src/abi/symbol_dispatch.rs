//! Unified dispatch for stdlib + runtime FFI mangling. The module
//! path's prefix picks the right namespace:
//! - `"runtime/..."` → [`runtime_symbol`]
//! - anything else (`"std/..."`, bare module name) → [`stdlib_symbol`]
//!
//! Use this when the call site can see either kind of module — the
//! stdlib_class synthesizer in sema does, since runtime/lang and
//! runtime/console live in the same metadata namespace as the
//! std/... entries.

use super::{runtime_symbol, stdlib_symbol};

pub fn mangle(module_path: &str, symbol_path: &str) -> String {
    if module_path.starts_with("runtime/") {
        runtime_symbol::mangle(module_path, symbol_path)
    } else {
        stdlib_symbol::mangle(module_path, symbol_path)
    }
}

pub fn mangle_method(module_path: &str, class: &str, method: &str) -> String {
    if module_path.starts_with("runtime/") {
        runtime_symbol::mangle_method(module_path, class, method)
    } else {
        stdlib_symbol::mangle_method(module_path, class, method)
    }
}

/// The canonical tail of a class-method FFI symbol: `_{class}_{method}`,
/// the method's `.` separators flattened to `_`. Both
/// [`runtime_symbol::mangle_method`] and [`stdlib_symbol::mangle_method`]
/// build their full symbol around this suffix, so the rule has a single
/// definition. A consumer that holds only the HIR — no module path to
/// rebuild the whole symbol, such as the sema trait-vtable resolver
/// matching a synthesised method — recognises the method by this tail
/// rather than re-encoding the mangling rule.
pub fn method_symbol_suffix(class: &str, method: &str) -> String {
    format!("_{}_{}", class, method.replace('.', "_"))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The prefix decides the namespace: a wrong branch links a stdlib
    /// call against a runtime symbol (or vice versa) and fails at
    /// link — or worse, resolves a homonym.
    #[test]
    fn test_mangle_routes_runtime_prefix_to_runtime_namespace() {
        let s = mangle("runtime/lang", "foo");
        assert!(s.starts_with(runtime_symbol::PREFIX), "got {s}");
        let m = mangle_method("runtime/lang", "Object", "toString");
        assert!(m.starts_with(runtime_symbol::PREFIX), "got {m}");
    }

    #[test]
    fn test_mangle_routes_everything_else_to_stdlib_namespace() {
        for module in ["std/collections", "collections"] {
            let s = mangle(module, "foo");
            assert!(s.starts_with(stdlib_symbol::PREFIX), "got {s}");
            let m = mangle_method(module, "List", "push");
            assert!(m.starts_with(stdlib_symbol::PREFIX), "got {m}");
        }
    }

    #[test]
    fn test_method_symbol_suffix_flattens_dot_separators() {
        assert_eq!(method_symbol_suffix("List", "push"), "_List_push");
        assert_eq!(method_symbol_suffix("Map", "entry.key"), "_Map_entry_key");
    }

    /// Both manglers must end in the shared suffix — the sema
    /// trait-vtable resolver recognises a method by that tail alone.
    #[test]
    fn test_both_manglers_build_around_the_shared_method_suffix() {
        let suffix = method_symbol_suffix("List", "push");
        assert!(mangle_method("std/collections", "List", "push").ends_with(&suffix));
        assert!(mangle_method("runtime/lang", "List", "push").ends_with(&suffix));
    }
}

//! Unified dispatch for stdlib + runtime FFI mangling. The module
//! path's prefix picks the right namespace:
//! - `"runtime/..."` → [`runtime_symbol`]
//! - anything else (`"std/..."`, bare module name) → [`stdlib_symbol`]
//!
//! Use this when the call site can see either kind of module — the
//! stdlib_class synthesizer in sema does, since runtime/lang and
//! runtime/console live in the same metadata namespace as the
//! std/... entries.

pub fn mangle(module_path: &str, symbol_path: &str) -> String {
    if module_path.starts_with("runtime/") {
        super::runtime_symbol::mangle(module_path, symbol_path)
    } else {
        super::stdlib_symbol::mangle(module_path, symbol_path)
    }
}

pub fn mangle_method(module_path: &str, class: &str, method: &str) -> String {
    if module_path.starts_with("runtime/") {
        super::runtime_symbol::mangle_method(module_path, class, method)
    } else {
        super::stdlib_symbol::mangle_method(module_path, class, method)
    }
}

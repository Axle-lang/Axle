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
/// rebuild the whole symbol, such as the sema interface-vtable resolver
/// matching a synthesised method — recognises the method by this tail
/// rather than re-encoding the mangling rule.
pub fn method_symbol_suffix(class: &str, method: &str) -> String {
    format!("_{}_{}", class, method.replace('.', "_"))
}

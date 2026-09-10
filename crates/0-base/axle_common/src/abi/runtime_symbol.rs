//! FFI name mangling for the `axle_runtime` crate's user-callable
//! classes. Parallel to `stdlib_symbol::*` — only the prefix
//! differs (`__axle_runtime_` instead of `__axle_stdlib_`). Module
//! paths are conventionally `runtime/<module>` (e.g.,
//! `runtime/lang`).

use super::symbol_dispatch;

pub const PREFIX: &str = "__axle_runtime_";

/// Build a runtime FFI name from a module path and a symbol
/// name. See [`super::stdlib_symbol::mangle`] for the full
/// description — same rules, different prefix.
pub fn mangle(module_path: &str, symbol_path: &str) -> String {
    let module_flat = module_path
        .trim_start_matches("runtime/")
        .replace('/', "_")
        .to_ascii_lowercase();
    let symbol_flat = symbol_path.replace('.', "_");
    format!("{}{}_{}", PREFIX, module_flat, symbol_flat)
}

/// Class-method form. See [`super::stdlib_symbol::mangle_method`].
pub fn mangle_method(module_path: &str, class: &str, method: &str) -> String {
    let module_flat = module_path
        .trim_start_matches("runtime/")
        .replace('/', "_")
        .to_ascii_lowercase();
    let suffix = symbol_dispatch::method_symbol_suffix(class, method);
    format!("{}{}{}", PREFIX, module_flat, suffix)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mangles_runtime_method() {
        assert_eq!(
            mangle_method("runtime/lang", "Object", "equals"),
            "__axle_runtime_lang_Object_equals"
        );
    }

    #[test]
    fn mangles_runtime_free_fn() {
        assert_eq!(
            mangle("runtime/lang", "captureStackTrace"),
            "__axle_runtime_lang_captureStackTrace"
        );
    }

    #[test]
    fn prefix_distinct_from_stdlib() {
        assert!(mangle("runtime/lang", "x").starts_with(PREFIX));
        assert!(!mangle("runtime/lang", "x").starts_with(super::super::stdlib_symbol::PREFIX));
    }
}

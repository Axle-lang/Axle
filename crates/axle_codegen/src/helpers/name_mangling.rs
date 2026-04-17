//! Module-qualified LLVM type naming.
//!
//! When two modules each declare a `struct Point`, the LLVM symbol
//! space needs to tell them apart. We mangle the source name with
//! the compilation-unit module name: `axle_main::Point`.
//! Sema-level lookups still use the bare Axle name, so callers see
//! no change.

/// Mangle an Axle type name into a module-qualified LLVM type name.
///
/// When the module name is empty (shouldn't happen in practice, but
/// cheap to guard) we return the bare name so behaviour matches the
/// pre-T7 codepath.
pub(crate) fn mangle_type_name(module_name: &str, type_name: &str) -> String {
    if module_name.is_empty() {
        type_name.to_string()
    } else {
        format!("{}::{}", module_name, type_name)
    }
}

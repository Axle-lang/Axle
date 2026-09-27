//! User-crate FFI symbol mangling — single source of truth for the
//! `__axle_crate_*` names sema stamps onto a `HirFunction::link_symbol`
//! and `axle_codegen::hir_codegen` emits.
//!
//! Mangling rule: `__axle_crate_{crate}_{symbol_flat}` where `crate` is
//! the owning crate's package name and `symbol_flat` is the HIR symbol
//! key (free-fn name or `Class.method`) with `::` / `.` flattened to
//! `_`. This is the multi-crate analogue of [`super::stdlib_symbol`]:
//! it keeps two crates' identically-named items (`fn add` in `a` and in
//! `b`) from colliding at link time. The root `bin`'s `main` is never
//! routed through here — it stays the unmangled `main`.
//!
//! Only the prefix is a constant; every name is built at the call site
//! via [`mangle`] so the rule has one definition.

/// Shared prefix for every user-crate FFI export.
pub const PREFIX: &str = "__axle_crate_";

/// Build a user-crate FFI name from the owning crate's package name and
/// a symbol key (free-fn name or `Class.method` form). `::` and `.` are
/// flattened to `_` so the result is a legal symbol identifier.
///
/// Examples:
/// - `mangle("mathx", "dot")` → `"__axle_crate_mathx_dot"`
/// - `mangle("mathx", "Vec3.add")` → `"__axle_crate_mathx_Vec3_add"`
pub fn mangle(crate_name: &str, symbol_path: &str) -> String {
    let symbol_flat = symbol_path.replace("::", "_").replace('.', "_");
    format!("{}{}_{}", PREFIX, crate_name, symbol_flat)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mangle_free_fn() {
        assert_eq!(mangle("mathx", "dot"), "__axle_crate_mathx_dot");
    }

    #[test]
    fn mangle_method_flattens_separators() {
        assert_eq!(mangle("mathx", "Vec3.add"), "__axle_crate_mathx_Vec3_add");
        assert_eq!(mangle("mathx", "Vec3::add"), "__axle_crate_mathx_Vec3_add");
    }
}

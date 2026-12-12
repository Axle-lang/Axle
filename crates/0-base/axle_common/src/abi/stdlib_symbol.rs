//! Stdlib FFI symbol mangling — single source of truth for the
//! `__axle_stdlib_*` names produced by
//! `crates/5-stdlib/axle_stdlib/native/*.rs` and consumed by
//! `axle_codegen_lowering`.
//!
//! Mangling rule: `__axle_stdlib_{module_flat}_{symbol_flat}` where
//! `module_flat` is the `"std/…"` path with `/` → `_` and lowercased,
//! and `symbol_flat` is the Axle symbol path with `.` → `_` and the
//! original casing preserved.
//!
//! Only the prefix is exposed as a constant — every other name is
//! built at the call site via [`mangle`] / [`mangle_method`] so the
//! rule has exactly one definition in the codebase.
//! Shared prefix for every stdlib FFI export.

use super::symbol_dispatch;

pub const PREFIX: &str = "__axle_stdlib_";

/// Last segment of a module path — the stem under which the
/// FFI symbols are namespaced. `std/text/regex` → `regex`.
/// Stems are globally unique across the stdlib tree, so the
/// stem alone keeps the FFI namespace flat (and stable across
/// the group-dir reorganisation that introduced hierarchical
/// user-facing paths).
fn module_stem(module_path: &str) -> String {
    module_path
        .rsplit('/')
        .next()
        .unwrap_or("")
        .to_ascii_lowercase()
}

/// Build a stdlib FFI name from a module path and a symbol
/// name (free fn or `Class.method` form). The FFI namespace
/// keys on the module **stem** (last segment) — group dirs
/// in the user-facing path don't bleed into the symbol.
///
/// Examples:
/// - `mangle("std/io/io", "println")` → `"__axle_stdlib_io_println"`
/// - `mangle("std/io/io", "File.readAll")` → `"__axle_stdlib_io_File_readAll"`
/// - `mangle("std/text/text", "__string_concat")` → `"__axle_stdlib_text___string_concat"`
pub fn mangle(module_path: &str, symbol_path: &str) -> String {
    let stem = module_stem(module_path);
    let symbol_flat = symbol_path.replace('.', "_");
    format!("{}{}_{}", PREFIX, stem, symbol_flat)
}

/// Same as [`mangle`] but for a class method — the class name
/// is inserted between the module stem and the method name.
///
/// `mangle_method("std/io/io", "File", "readAll")`
///   → `"__axle_stdlib_io_File_readAll"`
pub fn mangle_method(module_path: &str, class: &str, method: &str) -> String {
    let stem = module_stem(module_path);
    let suffix = symbol_dispatch::method_symbol_suffix(class, method);
    format!("{}{}{}", PREFIX, stem, suffix)
}

/// The four ABI mono dimensions every generic stdlib class
/// instantiation collapses to. Order matters: it is the
/// canonical order used in symbol mangling.
///
/// - `i32` absorbs `i8` / `i16` / `i32` / `bool` / `char` only.
/// - `i64` absorbs `i64` **and every Axle class type** — both
///   `i64`-handle stdlib classes and heap-pointer user classes are
///   64-bit values at the runtime ABI, so a single `Vec<i64>` backs
///   `Vec<MyClass>`. Routing a class through the `i32` slot would
///   truncate every store at the FFI boundary.
/// - `u32` absorbs `u8` / `u16` / `u32`, and `u64` absorbs `u64`. They are
///   distinct from the signed slots of the same width on purpose: the
///   dimension picks which instantiated body a call reaches, and a body
///   compiled for signed elements compares, divides and prints them wrong.
/// - `f64` absorbs `f32` and `f64`.
/// - `string` flows through the `AxleString` marshalling type.
///
/// The single decider is
/// `axle_sema_lowering::hir_builder::stdlib_class::instantiate::args::mono_dimension_in`
/// — this list is the set of legal results, not the collapse rule.
pub const MONO_DIMS: &[&str] = &["i32", "i64", "u32", "u64", "f64", "string"];

/// Validate that `dim` is one of the supported mono dimensions. Used by build.rs / codegen to refuse a malformed
/// mangling rather than emitting a symbol that nothing provides.
pub fn is_mono_dim(dim: &str) -> bool {
    MONO_DIMS.contains(&dim)
}

/// Generic-method form. Mangles to
/// `__axle_stdlib_{stem}_{Class}_{T1}_{T2}…_{method}` where each
/// `Ti` is one of [`MONO_DIMS`]. Caller is responsible for having
/// already collapsed the user-visible type to its mono dimension
/// (see `axle_hir_core::ty::repr::dimension::mono_dimension`).
///
/// Example:
///   `mangle_generic_method("std/collections", "ArrayList",
///                          &["i32"], "add")`
///     → `"__axle_stdlib_collections_ArrayList_i32_add"`
///
///   `mangle_generic_method("std/collections", "HashMap",
///                          &["string", "i64"], "put")`
///     → `"__axle_stdlib_collections_HashMap_string_i64_put"`
///
/// Returns `Err` if any dim is not in [`MONO_DIMS`] — the caller
/// is expected to validate upstream, but a malformed dim is
/// surfaced as a typed error rather than a process abort (a
/// `panic!` here would crash the whole compile pipeline; a
/// malformed mangling would otherwise silently produce a symbol
/// nobody defines).
pub fn mangle_generic_method(
    module_path: &str,
    class: &str,
    type_args: &[&str],
    method: &str,
) -> Result<String, String> {
    for dim in type_args {
        if !is_mono_dim(dim) {
            return Err(format!(
                "mangle_generic_method: `{}` is not a valid mono dimension \
                 (expected one of {:?})",
                dim, MONO_DIMS,
            ));
        }
    }
    let stem = module_stem(module_path);
    let method_flat = method.replace('.', "_");
    let dims = type_args.join("_");
    Ok(format!(
        "{}{}_{}_{}_{}",
        PREFIX, stem, class, dims, method_flat
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::abi::stdlib_text;

    #[test]
    fn mangles_free_function() {
        // Umbrella module (stem == group) keys on the
        // collapsed `std/<group>` form.
        assert_eq!(mangle("std/io", "println"), "__axle_stdlib_io_println");
        assert_eq!(mangle("std/sys", "exit"), "__axle_stdlib_sys_exit");
    }

    #[test]
    fn mangles_method_form() {
        assert_eq!(
            mangle_method("std/io", "File", "readAll"),
            "__axle_stdlib_io_File_readAll"
        );
    }

    #[test]
    fn mangles_internal_prefix() {
        assert_eq!(
            mangle("std/text", "__string_concat"),
            "__axle_stdlib_text___string_concat"
        );
    }

    /// The pre-computed `STRING_CONCAT_MANGLED` const (keyed by the codegen
    /// attribute catalogue) must track the live mangling — if `mangle` ever
    /// changes, this fails instead of silently un-stamping `__stringConcat`.
    #[test]
    fn string_concat_mangled_const_tracks_mangle() {
        assert_eq!(
            stdlib_text::STRING_CONCAT_MANGLED,
            mangle("std/text", "__string_concat")
        );
    }

    #[test]
    fn nested_module_path_keys_on_stem() {
        // Sub-module within a group keeps the full
        // `std/<group>/<stem>` path; the FFI mangling drops
        // the group and keys on the stem alone.
        assert_eq!(
            mangle("std/text/regex", "Pattern.matches"),
            "__axle_stdlib_regex_Pattern_matches"
        );
    }

    #[test]
    fn mangles_generic_method_single_type_arg() {
        assert_eq!(
            mangle_generic_method("std/collections", "ArrayList", &["i32"], "add").unwrap(),
            "__axle_stdlib_collections_ArrayList_i32_add"
        );
        assert_eq!(
            mangle_generic_method("std/collections", "ArrayList", &["string"], "get").unwrap(),
            "__axle_stdlib_collections_ArrayList_string_get"
        );
    }

    #[test]
    fn mangles_generic_method_two_type_args() {
        assert_eq!(
            mangle_generic_method("std/collections", "HashMap", &["string", "i64"], "put").unwrap(),
            "__axle_stdlib_collections_HashMap_string_i64_put"
        );
    }

    #[test]
    fn generic_mangling_rejects_unknown_dim() {
        let err = mangle_generic_method("std/collections", "ArrayList", &["bogus"], "add");
        assert!(err.is_err());
        assert!(err.unwrap_err().contains("is not a valid mono dimension"));
    }

    #[test]
    fn mono_dims_are_validated() {
        for d in MONO_DIMS {
            assert!(is_mono_dim(d));
        }
        // `u32` and `u64` are dimensions of their own; `i8` / `f32` are not,
        // because they collapse onto a wider slot rather than getting one.
        assert!(is_mono_dim("u32"));
        assert!(is_mono_dim("u64"));
        assert!(!is_mono_dim("i8"));
        assert!(!is_mono_dim("f32"));
        assert!(!is_mono_dim("MyClass"));

        // The signed and unsigned slots of one width are distinct, which is
        // what keeps `ArrayList<u32>` from reaching the body compiled to read
        // its elements as signed.
        assert_ne!(MONO_DIMS.iter().position(|d| *d == "i32"), None);
        assert_ne!(MONO_DIMS.iter().position(|d| *d == "u32"), None);
        assert_ne!(
            MONO_DIMS.iter().position(|d| *d == "i32"),
            MONO_DIMS.iter().position(|d| *d == "u32")
        );
    }

    #[test]
    fn every_mangled_name_starts_with_the_prefix() {
        for (module, sym) in [
            ("std/io", "print"),
            ("std/sys", "now"),
            ("std/text", "__string_concat"),
        ] {
            assert!(mangle(module, sym).starts_with(PREFIX));
        }
    }
}

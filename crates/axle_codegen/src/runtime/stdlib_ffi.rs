//! FFI (Foreign Function Interface) declarations for stdlib imports.
//!
//! This module declares LLVM extern functions that link to Rust stdlib implementations.
//! All functions follow the naming convention: `__axle_stdlib_{module}_{function}`
//!
//! Example: `"std/io"` module + `file_read_all` function → `__axle_stdlib_io_file_read_all`

use axle_ast::{DeclarationKind, Program};
use axle_common::abi::{fn_name, mod_path};
use inkwell::context::Context;
use inkwell::module::Module;
use inkwell::types::BasicMetadataTypeEnum;
use inkwell::values::FunctionValue;
use std::collections::HashMap;

// ============================================================================
// Stdlib Import Constants
// ============================================================================

/// Prefix for stdlib import source paths (e.g., "std/io", "std/net")
const STDLIB_SOURCE_PREFIX: &str = "std/";

/// Prefix for stdlib FFI function names. Canonical definition
/// lives in `axle_common::abi::stdlib_symbol::PREFIX`; re-exported
/// here so existing call sites don't need to change their import.
pub(crate) const STDLIB_FFI_PREFIX: &str = axle_common::abi::stdlib_symbol::PREFIX;

/// Declare LLVM extern functions for all stdlib imports in the program.
///
/// Scans the program for import declarations that start with "STDLIB_SOURCE_PREFIX" and generates
/// opaque extern function declarations for each imported item. The actual linking
/// to Rust stdlib implementations happens at link time via the C FFI exports.
///
/// Returns a map of local names → LLVM function values that can be merged into
/// the codegen's function table.
pub fn declare_stdlib_imports<'ctx>(
    context: &'ctx Context,
    module: &Module<'ctx>,
    program: &Program,
) -> HashMap<String, FunctionValue<'ctx>> {
    let mut functions = HashMap::new();
    let ptr_type = context.ptr_type(Default::default());

    // Scan all imports in the program
    for decl in &program.declarations {
        if let DeclarationKind::Import(imp) = &decl.kind {
            if !imp.source.starts_with(STDLIB_SOURCE_PREFIX) {
                continue;
            }

            // For each imported item, generate an extern function.
            for item in &imp.items {
                let local_name = item
                    .alias
                    .as_deref()
                    .unwrap_or(item.name.as_str())
                    .to_string();

                let ffi_name = ffi_symbol_name(&imp.source, &item.name);

                // Audit AXLE_STDLIB_REFONTE.md §14 — pick the real
                // FFI signature when the item is a known prelude
                // builtin. Everything else still falls back to the
                // opaque `(ptr, ptr) -> ptr` shape; that fallback
                // goes away with S.10b once the full StdlibMetadata
                // path (S.7) is on the hot path and every extern
                // derives its signature from the metadata.
                let fn_type = match prelude_signature(context, &imp.source, &item.name) {
                    Some(ty) => ty,
                    None => ptr_type.fn_type(
                        &[
                            BasicMetadataTypeEnum::PointerType(ptr_type),
                            BasicMetadataTypeEnum::PointerType(ptr_type),
                        ],
                        false,
                    ),
                };
                let fn_value = module.add_function(&ffi_name, fn_type, None);
                functions.insert(local_name, fn_value);
            }
        }
    }

    functions
}

/// Audit AXLE_STDLIB_REFONTE.md §14 — return the *real* LLVM
/// function type for one of the five prelude builtins when the
/// caller references it via a stdlib import. Matches the Rust
/// signatures exported by `crates/axle_stdlib/native/{io,system}.rs`
/// under the `#[axle_native]` attribute.
///
/// Returned types:
///   print   / println          → `(AxleString) -> void`
///   exit                       → `(i32) -> void`
///   sleep                      → `(i64) -> void`
///   now                        → `() -> i64`
///
/// `AxleString` is `{ i8*, i64 }` per audit §8.3 — identical layout
/// to the `#[repr(C)]` struct in `axle_stdlib::native::marshal`.
fn prelude_signature<'ctx>(
    context: &'ctx Context,
    source: &str,
    item: &str,
) -> Option<inkwell::types::FunctionType<'ctx>> {
    let axle_string = axle_string_type(context);
    let ptr_type = context.ptr_type(Default::default());
    let i32_type = context.i32_type();
    let i64_type = context.i64_type();
    let void_type = context.void_type();

    match (source, item) {
        (mod_path::IO, fn_name::PRINT) | (mod_path::IO, fn_name::PRINTLN) => {
            // (AxleString) -> void. `AxleString` is a struct; the
            // C ABI passes it as two fields (ptr + i64), so we
            // surface the two fields directly in the LLVM sig —
            // matches `pub extern "C" fn …(s: AxleString)` on the
            // Rust side.
            Some(void_type.fn_type(
                &[
                    BasicMetadataTypeEnum::PointerType(ptr_type),
                    BasicMetadataTypeEnum::IntType(i64_type),
                ],
                false,
            ))
        }
        (mod_path::SYSTEM, fn_name::EXIT) => Some(void_type.fn_type(
            &[BasicMetadataTypeEnum::IntType(i32_type)],
            false,
        )),
        (mod_path::SYSTEM, fn_name::SLEEP) => Some(void_type.fn_type(
            &[BasicMetadataTypeEnum::IntType(i64_type)],
            false,
        )),
        (mod_path::SYSTEM, fn_name::NOW) => Some(i64_type.fn_type(&[], false)),
        _ => None,
    }
}

/// LLVM struct type for the C-level `AxleString` — a `{ i8*, i64 }`
/// pair. Kept as a function so the legacy codegen can build one
/// without pulling in the hir_codegen crate.
fn axle_string_type(context: &'_ Context) -> inkwell::types::StructType<'_> {
    let ptr = context.ptr_type(Default::default());
    let i64 = context.i64_type();
    context.struct_type(
        &[
            inkwell::types::BasicTypeEnum::PointerType(ptr),
            inkwell::types::BasicTypeEnum::IntType(i64),
        ],
        false,
    )
}

/// Build a stdlib source path from a module name (test helper).
///
/// Convenience helper to construct source strings with proper prefix.
/// Example: `stdlib_source("io")` → `"std/io"`
#[cfg(test)]
pub fn stdlib_source(module: &str) -> String {
    format!("{}{}", STDLIB_SOURCE_PREFIX, module)
}

/// Generate the FFI symbol name for a stdlib function.
///
/// Convention: `__axle_stdlib_{module}_{function}`
///
/// Example:
/// - source: "std/io", item: "file_read_all" → "__axle_stdlib_io_file_read_all"
/// - source: "std/net", item: "http_get" → "__axle_stdlib_net_http_get"
pub fn ffi_symbol_name(source: &str, item: &str) -> String {
    let module = source
        .trim_start_matches(STDLIB_SOURCE_PREFIX)
        .replace('/', "_")
        .to_lowercase();
    format!("{}{}_{}", STDLIB_FFI_PREFIX, module, item)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_ffi_symbol_name_simple() {
        let name = ffi_symbol_name(&stdlib_source("io"), "file_read_all");
        assert_eq!(name, "__axle_stdlib_io_file_read_all");
    }

    #[test]
    fn test_ffi_symbol_name_nested() {
        let name = ffi_symbol_name(&stdlib_source("collections/hash"), "map_get");
        assert_eq!(name, "__axle_stdlib_collections_hash_map_get");
    }

    #[test]
    fn test_ffi_symbol_name_net() {
        let name = ffi_symbol_name(&stdlib_source("net"), "http_post");
        assert_eq!(name, "__axle_stdlib_net_http_post");
    }
}

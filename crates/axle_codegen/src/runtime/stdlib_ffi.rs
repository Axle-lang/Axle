//! FFI (Foreign Function Interface) declarations for stdlib imports.
//!
//! This module declares LLVM extern functions that link to Rust stdlib implementations.
//! All functions follow the naming convention: `__axle_stdlib_{module}_{function}`
//!
//! Example: `"std/io"` module + `file_read_all` function → `__axle_stdlib_io_file_read_all`

use axle_ast::{DeclarationKind, Program};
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

/// Prefix for stdlib FFI function names (e.g., "__axle_stdlib_io_file_read_all")
/// Canonical location for this constant (also removes duplicate from labels.rs)
pub(crate) const STDLIB_FFI_PREFIX: &str = "__axle_stdlib_";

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

            // For each imported item, generate an opaque extern function
            for item in &imp.items {
                let local_name = item
                    .alias
                    .as_deref()
                    .unwrap_or(item.name.as_str())
                    .to_string();

                // Map the item to an extern function
                // For now, use a generic signature: (ptr, ptr) -> ptr
                // The actual marshalling happens at the Axle→Rust boundary
                let ffi_name = ffi_symbol_name(&imp.source, &item.name);
                let fn_type = ptr_type.fn_type(
                    &[
                        BasicMetadataTypeEnum::PointerType(ptr_type),
                        BasicMetadataTypeEnum::PointerType(ptr_type),
                    ],
                    false, // Not variadic
                );
                let fn_value = module.add_function(&ffi_name, fn_type, None);
                functions.insert(local_name, fn_value);
            }
        }
    }

    functions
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

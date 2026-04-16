//! Runtime function declarations.
//!
//! Declares external C runtime functions that Axle programs link against.
//!
//! Function names and LLVM symbols are defined in [`axle_common::abi`] to ensure
//! consistency with the runtime implementations in [`axle_runtime`].
//! The key used in the functions map (Axle-visible name) may differ from the
//! LLVM symbol name. For example, "sleep" maps to "__axle_sleep" to avoid collision
//! with standard library symbols. Always look up using the Axle name.
//!
//! # Implementation
//!
//! All runtime functions are declared via the static catalog `RUNTIME_FUNCTIONS` in
//! [`axle_common::abi`]. This file implements a generic dispatcher that converts
//! abstract type descriptors into concrete LLVM types and declarations.

use axle_common::abi::{ParamTy, ReturnTy, RUNTIME_FUNCTIONS};
use inkwell::context::Context;
use inkwell::module::Module;
use inkwell::types::FunctionType;
use inkwell::values::FunctionValue;
use std::collections::HashMap;

/// Helper to declare a single runtime function and register it in the function map.
fn declare_fn<'ctx>(
    module: &Module<'ctx>,
    fn_name_key: &str,
    symbol_name: &str,
    fn_type: FunctionType<'ctx>,
    fns: &mut HashMap<String, FunctionValue<'ctx>>,
) {
    let fn_value = module.add_function(symbol_name, fn_type, None);
    fns.insert(fn_name_key.to_string(), fn_value);
}

/// Declares all runtime functions needed by compiled Axle programs.
///
/// This function iterates over the static `RUNTIME_FUNCTIONS` catalog
/// and converts each abstract type descriptor to a concrete LLVM function type,
/// then declares the function in the module.
pub fn declare_runtime_functions<'ctx>(
    context: &'ctx Context,
    module: &Module<'ctx>,
) -> HashMap<String, FunctionValue<'ctx>> {
    let mut functions = HashMap::new();

    // Create LLVM type objects
    let ptr = context.ptr_type(Default::default());
    let i32 = context.i32_type();
    let i64 = context.i64_type();
    let f64 = context.f64_type();
    let void = context.void_type();
    let string_struct = context.struct_type(&[ptr.into(), i64.into()], false);

    // Iterate over the catalog and declare each function
    for def in RUNTIME_FUNCTIONS {
        // Convert abstract param types to LLVM types
        let param_types: Vec<_> = def
            .params
            .iter()
            .map(|p| match p {
                ParamTy::Ptr => ptr.into(),
                ParamTy::I32 => i32.into(),
                ParamTy::I64 => i64.into(),
                ParamTy::F64 => f64.into(),
            })
            .collect();

        // Build the function type based on return type
        let fn_type = match def.ret {
            ReturnTy::Void => void.fn_type(&param_types, false),
            ReturnTy::Ptr => ptr.fn_type(&param_types, false),
            ReturnTy::I32 => i32.fn_type(&param_types, false),
            ReturnTy::I64 => i64.fn_type(&param_types, false),
            ReturnTy::StringStruct => string_struct.fn_type(&param_types, false),
        };

        // Declare the function
        declare_fn(
            module,
            def.axle_name,
            def.llvm_symbol,
            fn_type,
            &mut functions,
        );
    }

    functions
}

#[cfg(test)]
mod tests {
    use super::*;
    use axle_common::abi::fn_name;

    #[test]
    fn test_declare_runtime_functions() {
        let context = Context::create();
        let module = context.create_module("test");
        let funcs = declare_runtime_functions(&context, &module);

        // Verify all catalog entries are declared
        for def in RUNTIME_FUNCTIONS {
            assert!(
                funcs.contains_key(def.axle_name),
                "Missing runtime function: '{}'",
                def.axle_name
            );
        }

        // Verify we have exactly 24 functions (updated when PRINTF_LD was added)
        assert_eq!(funcs.len(), RUNTIME_FUNCTIONS.len());
        assert_eq!(funcs.len(), 24);
    }

    /// Test that malloc has the correct signature (1 parameter).
    #[test]
    fn test_malloc_signature() {
        let context = Context::create();
        let module = context.create_module("test");
        let funcs = declare_runtime_functions(&context, &module);

        let malloc = funcs.get(fn_name::MALLOC).unwrap();
        let fn_type = malloc.get_type();

        // malloc(i64) -> ptr, so 1 parameter
        assert_eq!(fn_type.count_param_types(), 1);
    }
}

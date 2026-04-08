//! Runtime function declarations.
//!
//! Declares external C runtime functions that Axle programs link against:
//! - malloc, free for memory management
//! - memcpy, memset for memory operations
//! - printf-like functions for output
//! - Axle-specific runtime functions
//!
//! Function names and LLVM symbols are defined in [`axle_common::abi`] to ensure
//! consistency with the runtime implementations in [`axle_runtime`].
//! The key used in the functions map (Axle-visible name) may differ from the
//! LLVM symbol name. For example, "sleep" maps to "__axle_sleep" to avoid collision
//! with standard library symbols. Always look up using the Axle name.

use axle_common::abi::{fn_name, symbol};
use inkwell::context::Context;
use inkwell::module::Module;
use std::collections::HashMap;

/// Declares all runtime functions needed by compiled Axle programs.
pub fn declare_runtime_functions<'ctx>(
    context: &'ctx Context,
    module: &Module<'ctx>,
) -> HashMap<String, inkwell::values::FunctionValue<'ctx>> {
    let mut functions = HashMap::new();

    // malloc(i64) -> ptr
    let malloc_fn = {
        let i64_type = context.i64_type();
        let ptr_type = context.ptr_type(Default::default());
        let fn_type = ptr_type.fn_type(&[i64_type.into()], false);
        module.add_function(symbol::MALLOC, fn_type, None)
    };
    functions.insert(fn_name::MALLOC.to_string(), malloc_fn);

    // free(ptr) -> void
    let free_fn = {
        let ptr_type = context.ptr_type(Default::default());
        let void_type = context.void_type();
        let fn_type = void_type.fn_type(&[ptr_type.into()], false);
        module.add_function(symbol::FREE, fn_type, None)
    };
    functions.insert(fn_name::FREE.to_string(), free_fn);

    // memcpy(ptr, ptr, i64) -> ptr
    let memcpy_fn = {
        let ptr_type = context.ptr_type(Default::default());
        let i64_type = context.i64_type();
        let fn_type = ptr_type.fn_type(&[ptr_type.into(), ptr_type.into(), i64_type.into()], false);
        module.add_function(symbol::MEMCPY, fn_type, None)
    };
    functions.insert(fn_name::MEMCPY.to_string(), memcpy_fn);

    // memset(ptr, i32, i64) -> ptr
    let memset_fn = {
        let ptr_type = context.ptr_type(Default::default());
        let i32_type = context.i32_type();
        let i64_type = context.i64_type();
        let fn_type = ptr_type.fn_type(&[ptr_type.into(), i32_type.into(), i64_type.into()], false);
        module.add_function(symbol::MEMSET, fn_type, None)
    };
    functions.insert(fn_name::MEMSET.to_string(), memset_fn);

    // printf_0(ptr) -> i32 (format string only, no args)
    let printf_0_fn = {
        let i32_type = context.i32_type();
        let ptr_type = context.ptr_type(Default::default());
        let fn_type = i32_type.fn_type(&[ptr_type.into()], false);
        module.add_function(symbol::PRINTF_0, fn_type, None)
    };
    functions.insert(fn_name::PRINTF_0.to_string(), printf_0_fn);

    // printf_s(ptr, ptr) -> i32 (format string + string arg)
    let printf_s_fn = {
        let i32_type = context.i32_type();
        let ptr_type = context.ptr_type(Default::default());
        let fn_type = i32_type.fn_type(&[ptr_type.into(), ptr_type.into()], false);
        module.add_function(symbol::PRINTF_S, fn_type, None)
    };
    functions.insert(fn_name::PRINTF_S.to_string(), printf_s_fn);

    // printf_d(ptr, i32) -> i32 (format string + int arg)
    let printf_d_fn = {
        let i32_type = context.i32_type();
        let ptr_type = context.ptr_type(Default::default());
        let fn_type = i32_type.fn_type(&[ptr_type.into(), i32_type.into()], false);
        module.add_function(symbol::PRINTF_D, fn_type, None)
    };
    functions.insert(fn_name::PRINTF_D.to_string(), printf_d_fn);

    // printf_f(ptr, f64) -> i32 (format string + float arg)
    let printf_f_fn = {
        let i32_type = context.i32_type();
        let ptr_type = context.ptr_type(Default::default());
        let f64_type = context.f64_type();
        let fn_type = i32_type.fn_type(&[ptr_type.into(), f64_type.into()], false);
        module.add_function(symbol::PRINTF_F, fn_type, None)
    };
    functions.insert(fn_name::PRINTF_F.to_string(), printf_f_fn);

    // System functions
    // exit(i32) -> void (LLVM symbol: __axle_exit)
    let exit_fn = {
        let i32_type = context.i32_type();
        let void_type = context.void_type();
        let fn_type = void_type.fn_type(&[i32_type.into()], false);
        module.add_function(symbol::EXIT, fn_type, None)
    };
    functions.insert(fn_name::EXIT.to_string(), exit_fn);

    // sleep(i64) -> void (LLVM symbol: __axle_sleep)
    let sleep_fn = {
        let i64_type = context.i64_type();
        let void_type = context.void_type();
        let fn_type = void_type.fn_type(&[i64_type.into()], false);
        module.add_function(symbol::SLEEP, fn_type, None)
    };
    functions.insert(fn_name::SLEEP.to_string(), sleep_fn);

    // now() -> i64 (LLVM symbol: __axle_now)
    let now_fn = {
        let i64_type = context.i64_type();
        let fn_type = i64_type.fn_type(&[], false);
        module.add_function(symbol::NOW, fn_type, None)
    };
    functions.insert(fn_name::NOW.to_string(), now_fn);

    functions
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_declare_runtime_functions() {
        let context = Context::create();
        let module = context.create_module("test");
        let funcs = declare_runtime_functions(&context, &module);

        // Memory functions
        assert!(funcs.contains_key(fn_name::MALLOC));
        assert!(funcs.contains_key(fn_name::FREE));
        assert!(funcs.contains_key(fn_name::MEMCPY));
        assert!(funcs.contains_key(fn_name::MEMSET));

        // I/O functions
        assert!(funcs.contains_key(fn_name::PRINTF_0));
        assert!(funcs.contains_key(fn_name::PRINTF_S));
        assert!(funcs.contains_key(fn_name::PRINTF_D));
        assert!(funcs.contains_key(fn_name::PRINTF_F));

        // System functions
        assert!(funcs.contains_key(fn_name::EXIT));
        assert!(funcs.contains_key(fn_name::SLEEP));
        assert!(funcs.contains_key(fn_name::NOW));

        assert_eq!(funcs.len(), 11);
    }

    /// Test that malloc has the correct parameter count.
    #[test]
    fn test_malloc_signature() {
        let context = Context::create();
        let module = context.create_module("test");
        let funcs = declare_runtime_functions(&context, &module);

        let malloc = funcs.get(fn_name::MALLOC).unwrap();
        let fn_type = malloc.get_type();

        // malloc takes one parameter (size: i64)
        assert_eq!(fn_type.count_param_types(), 1);
    }
}

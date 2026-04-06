//! Runtime function declarations.
//!
//! Declares external C runtime functions that Axle programs link against:
//! - malloc, free for memory management
//! - memcpy, memset for memory operations
//! - printf-like functions for output
//! - Axle-specific runtime functions
//!
//! NOTE: The key used in the functions map (Axle-visible name) may differ from the
//! LLVM symbol name. For example, "sleep" maps to "__axle_sleep" to avoid collision
//! with standard library symbols. Always look up using the Axle name.

use inkwell::context::Context;
use inkwell::module::Module;
use std::collections::HashMap;

// Axle-visible function names (used as map keys)
const FN_MALLOC: &str = "malloc";
const FN_FREE: &str = "free";
const FN_MEMCPY: &str = "memcpy";
const FN_MEMSET: &str = "memset";
const FN_PRINTF_0: &str = "axle_printf_0";
const FN_PRINTF_S: &str = "axle_printf_s";
const FN_PRINTF_D: &str = "axle_printf_d";
const FN_PRINTF_F: &str = "axle_printf_f";
const FN_EXIT: &str = "exit";
const FN_SLEEP: &str = "sleep";
const FN_NOW: &str = "now";

// LLVM symbol names (may differ from Axle names for namespace reasons)
const SYM_SLEEP: &str = "__axle_sleep";
const SYM_NOW: &str = "__axle_now";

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
        module.add_function("malloc", fn_type, None)
    };
    functions.insert("malloc".to_string(), malloc_fn);

    // free(ptr) -> void
    let free_fn = {
        let ptr_type = context.ptr_type(Default::default());
        let void_type = context.void_type();
        let fn_type = void_type.fn_type(&[ptr_type.into()], false);
        module.add_function("free", fn_type, None)
    };
    functions.insert("free".to_string(), free_fn);

    // memcpy(ptr, ptr, i64) -> ptr
    let memcpy_fn = {
        let ptr_type = context.ptr_type(Default::default());
        let i64_type = context.i64_type();
        let fn_type = ptr_type.fn_type(&[ptr_type.into(), ptr_type.into(), i64_type.into()], false);
        module.add_function("memcpy", fn_type, None)
    };
    functions.insert("memcpy".to_string(), memcpy_fn);

    // memset(ptr, i32, i64) -> ptr
    let memset_fn = {
        let ptr_type = context.ptr_type(Default::default());
        let i32_type = context.i32_type();
        let i64_type = context.i64_type();
        let fn_type = ptr_type.fn_type(&[ptr_type.into(), i32_type.into(), i64_type.into()], false);
        module.add_function("memset", fn_type, None)
    };
    functions.insert("memset".to_string(), memset_fn);

    // printf_0(ptr) -> i32 (format string only, no args)
    let printf_0_fn = {
        let i32_type = context.i32_type();
        let ptr_type = context.ptr_type(Default::default());
        let fn_type = i32_type.fn_type(&[ptr_type.into()], false);
        module.add_function("axle_printf_0", fn_type, None)
    };
    functions.insert("axle_printf_0".to_string(), printf_0_fn);

    // printf_s(ptr, ptr) -> i32 (format string + string arg)
    let printf_s_fn = {
        let i32_type = context.i32_type();
        let ptr_type = context.ptr_type(Default::default());
        let fn_type = i32_type.fn_type(&[ptr_type.into(), ptr_type.into()], false);
        module.add_function("axle_printf_s", fn_type, None)
    };
    functions.insert("axle_printf_s".to_string(), printf_s_fn);

    // printf_d(ptr, i32) -> i32 (format string + int arg)
    let printf_d_fn = {
        let i32_type = context.i32_type();
        let ptr_type = context.ptr_type(Default::default());
        let fn_type = i32_type.fn_type(&[ptr_type.into(), i32_type.into()], false);
        module.add_function("axle_printf_d", fn_type, None)
    };
    functions.insert("axle_printf_d".to_string(), printf_d_fn);

    // printf_f(ptr, f64) -> i32 (format string + float arg)
    let printf_f_fn = {
        let i32_type = context.i32_type();
        let ptr_type = context.ptr_type(Default::default());
        let f64_type = context.f64_type();
        let fn_type = i32_type.fn_type(&[ptr_type.into(), f64_type.into()], false);
        module.add_function("axle_printf_f", fn_type, None)
    };
    functions.insert("axle_printf_f".to_string(), printf_f_fn);

    // System functions
    // exit(i32) -> void
    let exit_fn = {
        let i32_type = context.i32_type();
        let void_type = context.void_type();
        let fn_type = void_type.fn_type(&[i32_type.into()], false);
        module.add_function("exit", fn_type, None)
    };
    functions.insert("exit".to_string(), exit_fn);

    // sleep(i64) -> void
    let sleep_fn = {
        let i64_type = context.i64_type();
        let void_type = context.void_type();
        let fn_type = void_type.fn_type(&[i64_type.into()], false);
        module.add_function("__axle_sleep", fn_type, None)
    };
    functions.insert("sleep".to_string(), sleep_fn);

    // now() -> i64
    let now_fn = {
        let i64_type = context.i64_type();
        let fn_type = i64_type.fn_type(&[], false);
        module.add_function("__axle_now", fn_type, None)
    };
    functions.insert("now".to_string(), now_fn);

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
        assert!(funcs.contains_key("malloc"));
        assert!(funcs.contains_key("free"));
        assert!(funcs.contains_key("memcpy"));
        assert!(funcs.contains_key("memset"));

        // I/O functions
        assert!(funcs.contains_key("axle_printf_0"));
        assert!(funcs.contains_key("axle_printf_s"));
        assert!(funcs.contains_key("axle_printf_d"));
        assert!(funcs.contains_key("axle_printf_f"));

        // System functions
        assert!(funcs.contains_key("exit"));
        assert!(funcs.contains_key("sleep"));
        assert!(funcs.contains_key("now"));

        assert_eq!(funcs.len(), 11);
    }

    /// Test that malloc has the correct parameter count.
    #[test]
    fn test_malloc_signature() {
        let context = Context::create();
        let module = context.create_module("test");
        let funcs = declare_runtime_functions(&context, &module);

        let malloc = funcs.get("malloc").unwrap();
        let fn_type = malloc.get_type();

        // malloc takes one parameter (size: i64)
        assert_eq!(fn_type.count_param_types(), 1);
    }
}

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

    // Concurrency functions
    // spawn(ptr) -> ptr (LLVM symbol: __axle_spawn)
    let spawn_fn = {
        let ptr_type = context.ptr_type(Default::default());
        let fn_type = ptr_type.fn_type(&[ptr_type.into()], false);
        module.add_function(symbol::SPAWN, fn_type, None)
    };
    functions.insert(fn_name::SPAWN.to_string(), spawn_fn);

    // future_get(ptr) -> ptr (LLVM symbol: __axle_future_get)
    let future_get_fn = {
        let ptr_type = context.ptr_type(Default::default());
        let fn_type = ptr_type.fn_type(&[ptr_type.into()], false);
        module.add_function(symbol::FUTURE_GET, fn_type, None)
    };
    functions.insert(fn_name::FUTURE_GET.to_string(), future_get_fn);

    // Exception functions
    // throw(ptr) -> void (LLVM symbol: __axle_throw)
    let throw_fn = {
        let ptr_type = context.ptr_type(Default::default());
        let void_type = context.void_type();
        let fn_type = void_type.fn_type(&[ptr_type.into()], false);
        module.add_function(symbol::THROW, fn_type, None)
    };
    functions.insert(fn_name::THROW.to_string(), throw_fn);

    // String functions
    // axle_string_concat(ptr, i64, ptr, i64) -> {ptr, i64}
    // (For MVP, just return a pointer)
    let string_concat_fn = {
        let ptr_type = context.ptr_type(Default::default());
        let i64_type = context.i64_type();
        let fn_type = ptr_type.fn_type(
            &[ptr_type.into(), i64_type.into(), ptr_type.into(), i64_type.into()],
            false,
        );
        module.add_function(symbol::STRING_CONCAT, fn_type, None)
    };
    functions.insert(fn_name::STRING_CONCAT.to_string(), string_concat_fn);

    // i64_to_string(i64) -> {ptr, i64}  (String struct)
    let i64_to_string_fn = {
        let ptr_type = context.ptr_type(Default::default());
        let i64_type = context.i64_type();
        let string_struct = context.struct_type(&[ptr_type.into(), i64_type.into()], false);
        let fn_type = string_struct.fn_type(&[i64_type.into()], false);
        module.add_function(symbol::I64_TO_STRING, fn_type, None)
    };
    functions.insert(fn_name::I64_TO_STRING.to_string(), i64_to_string_fn);

    // f64_to_string(f64) -> {ptr, i64}  (String struct)
    let f64_to_string_fn = {
        let ptr_type = context.ptr_type(Default::default());
        let i64_type = context.i64_type();
        let f64_type = context.f64_type();
        let string_struct = context.struct_type(&[ptr_type.into(), i64_type.into()], false);
        let fn_type = string_struct.fn_type(&[f64_type.into()], false);
        module.add_function(symbol::F64_TO_STRING, fn_type, None)
    };
    functions.insert(fn_name::F64_TO_STRING.to_string(), f64_to_string_fn);

    // bool_to_string(i1) -> {ptr, i64}  (String struct)
    let bool_to_string_fn = {
        let ptr_type = context.ptr_type(Default::default());
        let i64_type = context.i64_type();
        let bool_type = context.bool_type();
        let string_struct = context.struct_type(&[ptr_type.into(), i64_type.into()], false);
        let fn_type = string_struct.fn_type(&[bool_type.into()], false);
        module.add_function(symbol::BOOL_TO_STRING, fn_type, None)
    };
    functions.insert(fn_name::BOOL_TO_STRING.to_string(), bool_to_string_fn);

    // char_to_string(i32) -> {ptr, i64}  (String struct)
    let char_to_string_fn = {
        let ptr_type = context.ptr_type(Default::default());
        let i64_type = context.i64_type();
        let i32_type = context.i32_type();
        let string_struct = context.struct_type(&[ptr_type.into(), i64_type.into()], false);
        let fn_type = string_struct.fn_type(&[i32_type.into()], false);
        module.add_function(symbol::CHAR_TO_STRING, fn_type, None)
    };
    functions.insert(fn_name::CHAR_TO_STRING.to_string(), char_to_string_fn);

    // Memory/ownership functions
    // arena_allocate(i64) -> ptr
    let arena_allocate_fn = {
        let ptr_type = context.ptr_type(Default::default());
        let i64_type = context.i64_type();
        let fn_type = ptr_type.fn_type(&[i64_type.into()], false);
        module.add_function(symbol::ARENA_ALLOCATE, fn_type, None)
    };
    functions.insert(fn_name::ARENA_ALLOCATE.to_string(), arena_allocate_fn);

    // arena_reset() -> void
    let arena_reset_fn = {
        let void_type = context.void_type();
        let fn_type = void_type.fn_type(&[], false);
        module.add_function(symbol::ARENA_RESET, fn_type, None)
    };
    functions.insert(fn_name::ARENA_RESET.to_string(), arena_reset_fn);

    // refcount_increment(ptr) -> void
    let refcount_increment_fn = {
        let ptr_type = context.ptr_type(Default::default());
        let void_type = context.void_type();
        let fn_type = void_type.fn_type(&[ptr_type.into()], false);
        module.add_function(symbol::REFCOUNT_INCREMENT, fn_type, None)
    };
    functions.insert(fn_name::REFCOUNT_INCREMENT.to_string(), refcount_increment_fn);

    // refcount_decrement(ptr) -> void
    let refcount_decrement_fn = {
        let ptr_type = context.ptr_type(Default::default());
        let void_type = context.void_type();
        let fn_type = void_type.fn_type(&[ptr_type.into()], false);
        module.add_function(symbol::REFCOUNT_DECREMENT, fn_type, None)
    };
    functions.insert(fn_name::REFCOUNT_DECREMENT.to_string(), refcount_decrement_fn);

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

        // Concurrency functions
        assert!(funcs.contains_key(fn_name::SPAWN));
        assert!(funcs.contains_key(fn_name::FUTURE_GET));

        // Exception functions
        assert!(funcs.contains_key(fn_name::THROW));

        // String functions
        assert!(funcs.contains_key(fn_name::STRING_CONCAT));
        assert!(funcs.contains_key(fn_name::I64_TO_STRING));
        assert!(funcs.contains_key(fn_name::F64_TO_STRING));
        assert!(funcs.contains_key(fn_name::BOOL_TO_STRING));
        assert!(funcs.contains_key(fn_name::CHAR_TO_STRING));

        // Memory/ownership functions
        assert!(funcs.contains_key(fn_name::ARENA_ALLOCATE));
        assert!(funcs.contains_key(fn_name::ARENA_RESET));
        assert!(funcs.contains_key(fn_name::REFCOUNT_INCREMENT));
        assert!(funcs.contains_key(fn_name::REFCOUNT_DECREMENT));

        assert_eq!(funcs.len(), 23);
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

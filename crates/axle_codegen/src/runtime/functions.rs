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

    functions.extend(declare_memory_fns(context, module));
    functions.extend(declare_io_fns(context, module));
    functions.extend(declare_system_fns(context, module));
    functions.extend(declare_concurrency_fns(context, module));
    functions.extend(declare_exception_fns(context, module));
    functions.extend(declare_string_fns(context, module));
    functions.extend(declare_ownership_fns(context, module));

    functions
}

/// Declare memory management functions: malloc, free, memcpy, memset.
fn declare_memory_fns<'ctx>(
    context: &'ctx Context,
    module: &Module<'ctx>,
) -> HashMap<String, inkwell::values::FunctionValue<'ctx>> {
    let mut fns = HashMap::new();
    let i64_type = context.i64_type();
    let i32_type = context.i32_type();
    let ptr_type = context.ptr_type(Default::default());

    let malloc_fn = {
        let fn_type = ptr_type.fn_type(&[i64_type.into()], false);
        module.add_function(symbol::MALLOC, fn_type, None)
    };
    fns.insert(fn_name::MALLOC.to_string(), malloc_fn);

    let free_fn = {
        let void_type = context.void_type();
        let fn_type = void_type.fn_type(&[ptr_type.into()], false);
        module.add_function(symbol::FREE, fn_type, None)
    };
    fns.insert(fn_name::FREE.to_string(), free_fn);

    let memcpy_fn = {
        let fn_type = ptr_type.fn_type(&[ptr_type.into(), ptr_type.into(), i64_type.into()], false);
        module.add_function(symbol::MEMCPY, fn_type, None)
    };
    fns.insert(fn_name::MEMCPY.to_string(), memcpy_fn);

    let memset_fn = {
        let fn_type = ptr_type.fn_type(&[ptr_type.into(), i32_type.into(), i64_type.into()], false);
        module.add_function(symbol::MEMSET, fn_type, None)
    };
    fns.insert(fn_name::MEMSET.to_string(), memset_fn);

    fns
}

/// Declare I/O functions: printf_0, printf_s, printf_d, printf_f.
fn declare_io_fns<'ctx>(
    context: &'ctx Context,
    module: &Module<'ctx>,
) -> HashMap<String, inkwell::values::FunctionValue<'ctx>> {
    let mut fns = HashMap::new();
    let i32_type = context.i32_type();
    let f64_type = context.f64_type();
    let ptr_type = context.ptr_type(Default::default());

    let printf_0_fn = {
        let fn_type = i32_type.fn_type(&[ptr_type.into()], false);
        module.add_function(symbol::PRINTF_0, fn_type, None)
    };
    fns.insert(fn_name::PRINTF_0.to_string(), printf_0_fn);

    let printf_s_fn = {
        let fn_type = i32_type.fn_type(&[ptr_type.into(), ptr_type.into()], false);
        module.add_function(symbol::PRINTF_S, fn_type, None)
    };
    fns.insert(fn_name::PRINTF_S.to_string(), printf_s_fn);

    let printf_d_fn = {
        let fn_type = i32_type.fn_type(&[ptr_type.into(), i32_type.into()], false);
        module.add_function(symbol::PRINTF_D, fn_type, None)
    };
    fns.insert(fn_name::PRINTF_D.to_string(), printf_d_fn);

    let printf_f_fn = {
        let fn_type = i32_type.fn_type(&[ptr_type.into(), f64_type.into()], false);
        module.add_function(symbol::PRINTF_F, fn_type, None)
    };
    fns.insert(fn_name::PRINTF_F.to_string(), printf_f_fn);

    fns
}

/// Declare system functions: exit, sleep, now.
fn declare_system_fns<'ctx>(
    context: &'ctx Context,
    module: &Module<'ctx>,
) -> HashMap<String, inkwell::values::FunctionValue<'ctx>> {
    let mut fns = HashMap::new();
    let i32_type = context.i32_type();
    let i64_type = context.i64_type();
    let void_type = context.void_type();

    let exit_fn = {
        let fn_type = void_type.fn_type(&[i32_type.into()], false);
        module.add_function(symbol::EXIT, fn_type, None)
    };
    fns.insert(fn_name::EXIT.to_string(), exit_fn);

    let sleep_fn = {
        let fn_type = void_type.fn_type(&[i64_type.into()], false);
        module.add_function(symbol::SLEEP, fn_type, None)
    };
    fns.insert(fn_name::SLEEP.to_string(), sleep_fn);

    let now_fn = {
        let fn_type = i64_type.fn_type(&[], false);
        module.add_function(symbol::NOW, fn_type, None)
    };
    fns.insert(fn_name::NOW.to_string(), now_fn);

    fns
}

/// Declare concurrency functions: spawn, future_get.
fn declare_concurrency_fns<'ctx>(
    context: &'ctx Context,
    module: &Module<'ctx>,
) -> HashMap<String, inkwell::values::FunctionValue<'ctx>> {
    let mut fns = HashMap::new();
    let ptr_type = context.ptr_type(Default::default());

    let spawn_fn = {
        let fn_type = ptr_type.fn_type(&[ptr_type.into()], false);
        module.add_function(symbol::SPAWN, fn_type, None)
    };
    fns.insert(fn_name::SPAWN.to_string(), spawn_fn);

    let future_get_fn = {
        let fn_type = ptr_type.fn_type(&[ptr_type.into()], false);
        module.add_function(symbol::FUTURE_GET, fn_type, None)
    };
    fns.insert(fn_name::FUTURE_GET.to_string(), future_get_fn);

    fns
}

/// Declare exception functions: throw.
fn declare_exception_fns<'ctx>(
    context: &'ctx Context,
    module: &Module<'ctx>,
) -> HashMap<String, inkwell::values::FunctionValue<'ctx>> {
    let mut fns = HashMap::new();
    let ptr_type = context.ptr_type(Default::default());
    let void_type = context.void_type();

    let throw_fn = {
        let fn_type = void_type.fn_type(&[ptr_type.into()], false);
        module.add_function(symbol::THROW, fn_type, None)
    };
    fns.insert(fn_name::THROW.to_string(), throw_fn);

    fns
}

/// Declare string functions: string_concat, conversions (i64, f64, bool, char).
fn declare_string_fns<'ctx>(
    context: &'ctx Context,
    module: &Module<'ctx>,
) -> HashMap<String, inkwell::values::FunctionValue<'ctx>> {
    let mut fns = HashMap::new();
    let ptr_type = context.ptr_type(Default::default());
    let i32_type = context.i32_type();
    let i64_type = context.i64_type();
    let f64_type = context.f64_type();
    let bool_type = context.bool_type();
    let string_struct = context.struct_type(&[ptr_type.into(), i64_type.into()], false);

    let string_concat_fn = {
        let fn_type = ptr_type.fn_type(
            &[
                ptr_type.into(),
                i64_type.into(),
                ptr_type.into(),
                i64_type.into(),
            ],
            false,
        );
        module.add_function(symbol::STRING_CONCAT, fn_type, None)
    };
    fns.insert(fn_name::STRING_CONCAT.to_string(), string_concat_fn);

    let i64_to_string_fn = {
        let fn_type = string_struct.fn_type(&[i64_type.into()], false);
        module.add_function(symbol::I64_TO_STRING, fn_type, None)
    };
    fns.insert(fn_name::I64_TO_STRING.to_string(), i64_to_string_fn);

    let f64_to_string_fn = {
        let fn_type = string_struct.fn_type(&[f64_type.into()], false);
        module.add_function(symbol::F64_TO_STRING, fn_type, None)
    };
    fns.insert(fn_name::F64_TO_STRING.to_string(), f64_to_string_fn);

    let bool_to_string_fn = {
        let fn_type = string_struct.fn_type(&[bool_type.into()], false);
        module.add_function(symbol::BOOL_TO_STRING, fn_type, None)
    };
    fns.insert(fn_name::BOOL_TO_STRING.to_string(), bool_to_string_fn);

    let char_to_string_fn = {
        let fn_type = string_struct.fn_type(&[i32_type.into()], false);
        module.add_function(symbol::CHAR_TO_STRING, fn_type, None)
    };
    fns.insert(fn_name::CHAR_TO_STRING.to_string(), char_to_string_fn);

    fns
}

/// Declare ownership/memory functions: arena_allocate, arena_reset, refcount ops.
fn declare_ownership_fns<'ctx>(
    context: &'ctx Context,
    module: &Module<'ctx>,
) -> HashMap<String, inkwell::values::FunctionValue<'ctx>> {
    let mut fns = HashMap::new();
    let ptr_type = context.ptr_type(Default::default());
    let i64_type = context.i64_type();
    let void_type = context.void_type();

    let arena_allocate_fn = {
        let fn_type = ptr_type.fn_type(&[i64_type.into()], false);
        module.add_function(symbol::ARENA_ALLOCATE, fn_type, None)
    };
    fns.insert(fn_name::ARENA_ALLOCATE.to_string(), arena_allocate_fn);

    let arena_reset_fn = {
        let fn_type = void_type.fn_type(&[], false);
        module.add_function(symbol::ARENA_RESET, fn_type, None)
    };
    fns.insert(fn_name::ARENA_RESET.to_string(), arena_reset_fn);

    let refcount_increment_fn = {
        let fn_type = void_type.fn_type(&[ptr_type.into()], false);
        module.add_function(symbol::REFCOUNT_INCREMENT, fn_type, None)
    };
    fns.insert(
        fn_name::REFCOUNT_INCREMENT.to_string(),
        refcount_increment_fn,
    );

    let refcount_decrement_fn = {
        let fn_type = void_type.fn_type(&[ptr_type.into()], false);
        module.add_function(symbol::REFCOUNT_DECREMENT, fn_type, None)
    };
    fns.insert(
        fn_name::REFCOUNT_DECREMENT.to_string(),
        refcount_decrement_fn,
    );

    fns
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

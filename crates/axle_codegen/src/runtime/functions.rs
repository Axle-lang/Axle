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
) -> HashMap<String, FunctionValue<'ctx>> {
    let mut fns = HashMap::new();
    let i64_type = context.i64_type();
    let i32_type = context.i32_type();
    let ptr_type = context.ptr_type(Default::default());
    let void_type = context.void_type();

    declare_fn(
        module,
        fn_name::MALLOC,
        symbol::MALLOC,
        ptr_type.fn_type(&[i64_type.into()], false),
        &mut fns,
    );

    declare_fn(
        module,
        fn_name::FREE,
        symbol::FREE,
        void_type.fn_type(&[ptr_type.into()], false),
        &mut fns,
    );

    declare_fn(
        module,
        fn_name::MEMCPY,
        symbol::MEMCPY,
        ptr_type.fn_type(&[ptr_type.into(), ptr_type.into(), i64_type.into()], false),
        &mut fns,
    );

    declare_fn(
        module,
        fn_name::MEMSET,
        symbol::MEMSET,
        ptr_type.fn_type(&[ptr_type.into(), i32_type.into(), i64_type.into()], false),
        &mut fns,
    );

    fns
}

/// Declare I/O functions: printf_0, printf_s, printf_d, printf_f.
fn declare_io_fns<'ctx>(
    context: &'ctx Context,
    module: &Module<'ctx>,
) -> HashMap<String, FunctionValue<'ctx>> {
    let mut fns = HashMap::new();
    let i32_type = context.i32_type();
    let f64_type = context.f64_type();
    let ptr_type = context.ptr_type(Default::default());

    declare_fn(
        module,
        fn_name::PRINTF_0,
        symbol::PRINTF_0,
        i32_type.fn_type(&[ptr_type.into()], false),
        &mut fns,
    );

    declare_fn(
        module,
        fn_name::PRINTF_S,
        symbol::PRINTF_S,
        i32_type.fn_type(&[ptr_type.into(), ptr_type.into()], false),
        &mut fns,
    );

    declare_fn(
        module,
        fn_name::PRINTF_D,
        symbol::PRINTF_D,
        i32_type.fn_type(&[ptr_type.into(), i32_type.into()], false),
        &mut fns,
    );

    declare_fn(
        module,
        fn_name::PRINTF_F,
        symbol::PRINTF_F,
        i32_type.fn_type(&[ptr_type.into(), f64_type.into()], false),
        &mut fns,
    );

    fns
}

/// Declare system functions: exit, sleep, now.
fn declare_system_fns<'ctx>(
    context: &'ctx Context,
    module: &Module<'ctx>,
) -> HashMap<String, FunctionValue<'ctx>> {
    let mut fns = HashMap::new();
    let i32_type = context.i32_type();
    let i64_type = context.i64_type();
    let void_type = context.void_type();

    declare_fn(
        module,
        fn_name::EXIT,
        symbol::EXIT,
        void_type.fn_type(&[i32_type.into()], false),
        &mut fns,
    );

    declare_fn(
        module,
        fn_name::SLEEP,
        symbol::SLEEP,
        void_type.fn_type(&[i64_type.into()], false),
        &mut fns,
    );

    declare_fn(
        module,
        fn_name::NOW,
        symbol::NOW,
        i64_type.fn_type(&[], false),
        &mut fns,
    );

    fns
}

/// Declare concurrency functions: spawn, future_get.
fn declare_concurrency_fns<'ctx>(
    context: &'ctx Context,
    module: &Module<'ctx>,
) -> HashMap<String, FunctionValue<'ctx>> {
    let mut fns = HashMap::new();
    let ptr_type = context.ptr_type(Default::default());

    declare_fn(
        module,
        fn_name::SPAWN,
        symbol::SPAWN,
        ptr_type.fn_type(&[ptr_type.into()], false),
        &mut fns,
    );

    declare_fn(
        module,
        fn_name::FUTURE_GET,
        symbol::FUTURE_GET,
        ptr_type.fn_type(&[ptr_type.into()], false),
        &mut fns,
    );

    fns
}

/// Declare exception functions: throw.
fn declare_exception_fns<'ctx>(
    context: &'ctx Context,
    module: &Module<'ctx>,
) -> HashMap<String, FunctionValue<'ctx>> {
    let mut fns = HashMap::new();
    let ptr_type = context.ptr_type(Default::default());
    let void_type = context.void_type();

    declare_fn(
        module,
        fn_name::THROW,
        symbol::THROW,
        void_type.fn_type(&[ptr_type.into()], false),
        &mut fns,
    );

    fns
}

/// Declare string functions: string_concat, conversions (i64, f64, bool, char).
fn declare_string_fns<'ctx>(
    context: &'ctx Context,
    module: &Module<'ctx>,
) -> HashMap<String, FunctionValue<'ctx>> {
    let mut fns = HashMap::new();
    let ptr_type = context.ptr_type(Default::default());
    let i32_type = context.i32_type();
    let i64_type = context.i64_type();
    let f64_type = context.f64_type();
    let bool_type = context.bool_type();
    let string_struct = context.struct_type(&[ptr_type.into(), i64_type.into()], false);

    declare_fn(
        module,
        fn_name::STRING_CONCAT,
        symbol::STRING_CONCAT,
        ptr_type.fn_type(
            &[
                ptr_type.into(),
                i64_type.into(),
                ptr_type.into(),
                i64_type.into(),
            ],
            false,
        ),
        &mut fns,
    );

    declare_fn(
        module,
        fn_name::I64_TO_STRING,
        symbol::I64_TO_STRING,
        string_struct.fn_type(&[i64_type.into()], false),
        &mut fns,
    );

    declare_fn(
        module,
        fn_name::F64_TO_STRING,
        symbol::F64_TO_STRING,
        string_struct.fn_type(&[f64_type.into()], false),
        &mut fns,
    );

    declare_fn(
        module,
        fn_name::BOOL_TO_STRING,
        symbol::BOOL_TO_STRING,
        string_struct.fn_type(&[bool_type.into()], false),
        &mut fns,
    );

    declare_fn(
        module,
        fn_name::CHAR_TO_STRING,
        symbol::CHAR_TO_STRING,
        string_struct.fn_type(&[i32_type.into()], false),
        &mut fns,
    );

    fns
}

/// Declare ownership/memory functions: arena_allocate, arena_reset, refcount ops.
fn declare_ownership_fns<'ctx>(
    context: &'ctx Context,
    module: &Module<'ctx>,
) -> HashMap<String, FunctionValue<'ctx>> {
    let mut fns = HashMap::new();
    let ptr_type = context.ptr_type(Default::default());
    let i64_type = context.i64_type();
    let void_type = context.void_type();

    declare_fn(
        module,
        fn_name::ARENA_ALLOCATE,
        symbol::ARENA_ALLOCATE,
        ptr_type.fn_type(&[i64_type.into()], false),
        &mut fns,
    );

    declare_fn(
        module,
        fn_name::ARENA_RESET,
        symbol::ARENA_RESET,
        void_type.fn_type(&[], false),
        &mut fns,
    );

    declare_fn(
        module,
        fn_name::REFCOUNT_INCREMENT,
        symbol::REFCOUNT_INCREMENT,
        void_type.fn_type(&[ptr_type.into()], false),
        &mut fns,
    );

    declare_fn(
        module,
        fn_name::REFCOUNT_DECREMENT,
        symbol::REFCOUNT_DECREMENT,
        void_type.fn_type(&[ptr_type.into()], false),
        &mut fns,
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

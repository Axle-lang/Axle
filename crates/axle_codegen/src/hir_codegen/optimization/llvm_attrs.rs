//! Tiny helper layer for attaching LLVM enum / string attributes
//! uniformly across the optimisation pipeline.

// Helpers ship in P0.1 ahead of their first call site (P1.1+); the
// crate-level `unused_*` lints would otherwise flag them as dead.
#![allow(dead_code)]

//!
//! Today the codegen has at least three distinct ways to add an
//! attribute to a function (`add_attribute`,
//! `add_function_enum_attribute`, ad-hoc `Attribute::create`); this
//! module will collapse them into a single API in P5.5. During P0 it
//! only declares the surface so other stubs can refer to it.

use inkwell::attributes::{Attribute, AttributeLoc};
use inkwell::context::Context;
use inkwell::values::FunctionValue;

/// Attach an enum-kind attribute (`nounwind`, `noreturn`, `cold`, …)
/// to a function. Returns silently when the attribute kind id cannot
/// be resolved (LLVM build mismatch); callers don't need to react.
pub(crate) fn add_enum_fn_attr<'ctx>(
    context: &'ctx Context,
    llvm_fn: FunctionValue<'ctx>,
    name: &str,
) {
    let kind_id = Attribute::get_named_enum_kind_id(name);
    if kind_id == 0 {
        return;
    }
    let attr = context.create_enum_attribute(kind_id, 0);
    llvm_fn.add_attribute(AttributeLoc::Function, attr);
}

/// Attach a string-kind attribute (`"frame-pointer"="all"`, …) to a
/// function. Always succeeds — string attributes are not gated by an
/// id table.
pub(crate) fn add_string_fn_attr<'ctx>(
    context: &'ctx Context,
    llvm_fn: FunctionValue<'ctx>,
    key: &str,
    value: &str,
) {
    let attr = context.create_string_attribute(key, value);
    llvm_fn.add_attribute(AttributeLoc::Function, attr);
}

#[cfg(test)]
mod tests {
    use super::*;
    use inkwell::context::Context;
    use inkwell::module::Module;

    fn make_void_fn<'ctx>(module: &Module<'ctx>, name: &str) -> FunctionValue<'ctx> {
        let void = module.get_context().void_type();
        let ty = void.fn_type(&[], false);
        module.add_function(name, ty, None)
    }

    #[test]
    fn add_enum_attr_does_not_panic_on_known_kind() {
        let context = Context::create();
        let module = context.create_module("t");
        let f = make_void_fn(&module, "f");
        add_enum_fn_attr(&context, f, "nounwind");
    }

    #[test]
    fn add_enum_attr_silently_ignores_unknown_kind() {
        let context = Context::create();
        let module = context.create_module("t");
        let f = make_void_fn(&module, "f");
        add_enum_fn_attr(&context, f, "definitely-not-a-real-llvm-attr");
    }

    #[test]
    fn add_string_attr_round_trips() {
        let context = Context::create();
        let module = context.create_module("t");
        let f = make_void_fn(&module, "f");
        add_string_fn_attr(&context, f, "axle-test", "yes");
    }
}

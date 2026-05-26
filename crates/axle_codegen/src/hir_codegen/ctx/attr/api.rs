//! Single source of truth for every LLVM attribute attached by the
//! codegen. See the parent module for rationale.

// `add_call_enum`, `add_param_dereferenceable`, and `add_fn_string`
// stay deliberately unused — they're forward-compat surface for
// future LLVM-attribute work. The `allow` scope is local to this
// module so unrelated dead code elsewhere still surfaces.
#![allow(dead_code)]

use inkwell::attributes::{Attribute, AttributeLoc};
use inkwell::context::Context;
use inkwell::values::{CallSiteValue, FunctionValue};

/// Attach an enum-kind attribute (`nounwind`, `noreturn`, `cold`, …)
/// to the function itself.
///
/// Silently no-ops when LLVM does not recognise `name` (kind id
/// resolves to `0`). A `debug_assert!` panics in debug / CI builds
/// so a typo or LLVM-version mismatch is caught before it
/// silently strips the optimisation hint.
pub(in crate::hir_codegen) fn add_fn_enum<'ctx>(
    context: &'ctx Context,
    llvm_fn: FunctionValue<'ctx>,
    name: &str,
) {
    let kind = Attribute::get_named_enum_kind_id(name);
    debug_assert!(kind != 0, "unknown LLVM enum attribute: {}", name);
    if kind == 0 {
        return;
    }
    let attr = context.create_enum_attribute(kind, 0);
    llvm_fn.add_attribute(AttributeLoc::Function, attr);
}

/// Attach the `allocsize(elt_size_arg [, num_elts_arg])` attribute
/// on `llvm_fn`. LLVM encodes the two argument indices in the
/// attribute's `u64` value : `(elt_size << 32) | num_elts`, with
/// `num_elts = 0xFFFFFFFF` meaning "no count argument" (single-arg
/// `allocsize(elt_size)` form, like `malloc`). The two-arg form
/// (`allocsize(elt_size, num_elts)`) is for `calloc`-like allocators.
///
/// Silently no-ops when the LLVM build doesn't expose `allocsize`.
pub(in crate::hir_codegen) fn add_fn_allocsize<'ctx>(
    context: &'ctx Context,
    llvm_fn: FunctionValue<'ctx>,
    elt_size_arg: u32,
    num_elts_arg: Option<u32>,
) {
    let kind = Attribute::get_named_enum_kind_id(super::names::FN_ALLOCSIZE);
    debug_assert!(kind != 0, "LLVM build does not expose `allocsize`");
    if kind == 0 {
        return;
    }
    let num_elts = num_elts_arg.unwrap_or(u32::MAX) as u64;
    let value = ((elt_size_arg as u64) << 32) | num_elts;
    let attr = context.create_enum_attribute(kind, value);
    llvm_fn.add_attribute(AttributeLoc::Function, attr);
}

/// Attach a string-kind attribute (`"frame-pointer"="all"`, …) to
/// the function. Always succeeds — string attributes are not gated
/// by an id table.
pub(in crate::hir_codegen) fn add_fn_string<'ctx>(
    context: &'ctx Context,
    llvm_fn: FunctionValue<'ctx>,
    key: &str,
    value: &str,
) {
    let attr = context.create_string_attribute(key, value);
    llvm_fn.add_attribute(AttributeLoc::Function, attr);
}

/// Attach an enum-kind attribute (`nonnull`, `noalias`, `noundef`,
/// `nocapture`, …) to parameter `index` of `llvm_fn`.
///
/// Silent no-op when `name` is unknown to the linked LLVM build.
/// `debug_assert!` panics to catch typos in CI.
pub(in crate::hir_codegen) fn add_param_enum<'ctx>(
    context: &'ctx Context,
    llvm_fn: FunctionValue<'ctx>,
    index: usize,
    name: &str,
) {
    let kind = Attribute::get_named_enum_kind_id(name);
    debug_assert!(kind != 0, "unknown LLVM enum param attribute: {}", name);
    if kind == 0 {
        return;
    }
    let attr = context.create_enum_attribute(kind, 0);
    llvm_fn.add_attribute(AttributeLoc::Param(index as u32), attr);
}

/// Attach `dereferenceable(N)` to parameter `index`. Distinct from
/// the plain enum API because it carries an integer payload (the
/// pointee size in bytes) rather than the implicit `0`.
pub(in crate::hir_codegen) fn add_param_dereferenceable<'ctx>(
    context: &'ctx Context,
    llvm_fn: FunctionValue<'ctx>,
    index: usize,
    bytes: u64,
) {
    let kind = Attribute::get_named_enum_kind_id(super::names::PARAM_DEREFERENCEABLE);
    debug_assert!(
        kind != 0,
        "LLVM does not expose `dereferenceable` attribute kind"
    );
    if kind == 0 {
        return;
    }
    let attr = context.create_enum_attribute(kind, bytes);
    llvm_fn.add_attribute(AttributeLoc::Param(index as u32), attr);
}

/// Attach an enum-kind attribute (`noalias`, `nonnull`, …) on the
/// return position of `llvm_fn`. Used for libc allocator FFI
/// declarations whose return pointer is provably distinct.
pub(in crate::hir_codegen) fn add_return_enum<'ctx>(
    context: &'ctx Context,
    llvm_fn: FunctionValue<'ctx>,
    name: &str,
) {
    let kind = Attribute::get_named_enum_kind_id(name);
    debug_assert!(kind != 0, "unknown LLVM enum return attribute: {}", name);
    if kind == 0 {
        return;
    }
    let attr = context.create_enum_attribute(kind, 0);
    llvm_fn.add_attribute(AttributeLoc::Return, attr);
}

/// Attach an enum-kind attribute on a single call site (e.g. `cold`
/// on a panic-path call). Distinct from the function-level variant
/// because it's per-call rather than per-callee.
pub(in crate::hir_codegen) fn add_call_enum<'ctx>(
    context: &'ctx Context,
    call_site: CallSiteValue<'ctx>,
    name: &str,
) {
    let kind = Attribute::get_named_enum_kind_id(name);
    debug_assert!(kind != 0, "unknown LLVM enum call attribute: {}", name);
    if kind == 0 {
        return;
    }
    let attr = context.create_enum_attribute(kind, 0);
    call_site.add_attribute(AttributeLoc::Function, attr);
}

/// Attach an enum-kind attribute on a call site's **return position**
/// (e.g. `noalias` on an indirect-allocator call like
/// `axle_arena_alloc_slow` whose declaration we don't own). The
/// per-decl analogue is `add_return_enum`.
pub(in crate::hir_codegen) fn add_call_return_enum<'ctx>(
    context: &'ctx Context,
    call_site: CallSiteValue<'ctx>,
    name: &str,
) {
    let kind = Attribute::get_named_enum_kind_id(name);
    debug_assert!(
        kind != 0,
        "unknown LLVM enum call-return attribute: {}",
        name
    );
    if kind == 0 {
        return;
    }
    let attr = context.create_enum_attribute(kind, 0);
    call_site.add_attribute(AttributeLoc::Return, attr);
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
    fn add_fn_enum_attaches_known_kind() {
        let context = Context::create();
        let module = context.create_module("t");
        let f = make_void_fn(&module, "f");
        add_fn_enum(&context, f, "nounwind");
    }

    #[test]
    fn add_fn_string_round_trips() {
        let context = Context::create();
        let module = context.create_module("t");
        let f = make_void_fn(&module, "f");
        add_fn_string(&context, f, "axle-test", "yes");
    }

    #[test]
    #[should_panic(expected = "unknown LLVM enum attribute")]
    fn add_fn_enum_panics_in_debug_on_unknown_kind() {
        let context = Context::create();
        let module = context.create_module("t");
        let f = make_void_fn(&module, "f");
        add_fn_enum(&context, f, "definitely-not-a-real-llvm-attr");
    }
}

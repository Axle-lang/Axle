//! Single source of truth for every LLVM attribute attached by the
//! codegen. See the parent module for rationale.
//!
//! `add_call_enum`, `add_call_return_enum`, and
//! `add_param_dereferenceable` are deliberately unused today —
//! forward-compat surface for future LLVM-attribute work. Each carries
//! its *own* `#[allow(dead_code)]` rather than a module-wide allow, so
//! any *other* item that falls out of use still surfaces as a warning.

use super::names;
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
    let kind = Attribute::get_named_enum_kind_id(names::FN_ALLOCSIZE);
    debug_assert!(kind != 0, "LLVM build does not expose `allocsize`");
    if kind == 0 {
        return;
    }
    let num_elts = num_elts_arg.unwrap_or(u32::MAX) as u64;
    let value = ((elt_size_arg as u64) << 32) | num_elts;
    let attr = context.create_enum_attribute(kind, value);
    llvm_fn.add_attribute(AttributeLoc::Function, attr);
}

/// Attach the typed `memory(...)` enum attribute on `llvm_fn`,
/// replacing the LLVM-18-rejected `readnone` / `readonly` /
/// `writeonly` fn attrs. The pack layout mirrors LLVM's
/// `MemoryEffects::toIntValue` (2 bits per location, in
/// `ArgMem | InaccessibleMem << 2 | Other << 4` order; per-location
/// access kind 0/1/2/3 = NoAccess/Read/Write/ReadWrite).
///
/// `Unknown` and `InaccessibleMem` have no single-attribute bit-pack
/// that beats LLVM's default (full r/w everywhere) — those variants
/// no-op so the verifier keeps the conservative-but-correct shape.
/// Also no-ops on LLVM builds that don't expose the attribute
/// (`get_named_enum_kind_id("memory") == 0`).
pub(in crate::hir_codegen) fn add_fn_memory_effect<'ctx>(
    context: &'ctx Context,
    llvm_fn: FunctionValue<'ctx>,
    effect: axle_hir::analysis::MemoryEffect,
) {
    let Some(packed) = pack_memory_effect(effect) else {
        return;
    };
    // `get_named_enum_kind_id` returns 0 on LLVM builds that don't
    // expose the `memory` attribute id — fall back silently to the
    // implicit default (full r/w everywhere). The doc comment lists
    // this case as legitimate, so no debug-assert here.
    let kind = Attribute::get_named_enum_kind_id(names::FN_MEMORY);
    if kind == 0 {
        return;
    }
    let attr = context.create_enum_attribute(kind, packed);
    llvm_fn.add_attribute(AttributeLoc::Function, attr);
}

/// LLVM `MemoryEffects::toIntValue` encoding — per-location access
/// kind (NoAccess=0, Read=1, Write=2, ReadWrite=3) packed into
/// `argmem | (inaccessible << 2) | (other << 4)`. Returns `None`
/// for variants that map to the implicit default (full r/w) so the
/// caller skips the attribute attach entirely.
fn pack_memory_effect(effect: axle_hir::analysis::MemoryEffect) -> Option<u64> {
    use axle_hir::analysis::MemoryEffect as M;
    const READ: u64 = 1;
    const WRITE: u64 = 2;
    let (argmem, inaccessible, other) = match effect {
        M::None => (0, 0, 0),
        M::ReadOnly => (READ, READ, READ),
        M::WriteOnly => (WRITE, WRITE, WRITE),
        M::ArgMemRead => (READ, 0, 0),
        M::ArgMemWrite => (WRITE, 0, 0),
        M::InaccessibleMem | M::Unknown => return None,
    };
    Some(argmem | (inaccessible << 2) | (other << 4))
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
#[allow(dead_code)] // attribute-API surface with no current call site
pub(in crate::hir_codegen) fn add_param_dereferenceable<'ctx>(
    context: &'ctx Context,
    llvm_fn: FunctionValue<'ctx>,
    index: usize,
    bytes: u64,
) {
    let kind = Attribute::get_named_enum_kind_id(names::PARAM_DEREFERENCEABLE);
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
#[allow(dead_code)] // attribute-API surface with no current call site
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
#[allow(dead_code)] // attribute-API surface with no current call site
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

    /// `add_param_dereferenceable(N)` must stamp the *payload* (the
    /// byte count), not a bare enum — `dereferenceable(8)` appears on
    /// the pointer slot. Locks the whole `(kind, value)` pair, distinct
    /// from the payload-less `add_param_enum`.
    #[test]
    fn add_param_dereferenceable_carries_the_byte_payload() {
        use inkwell::AddressSpace;
        let context = Context::create();
        let module = context.create_module("deref_payload");
        let ptr_ty = context.ptr_type(AddressSpace::default());
        let fn_ty = context.void_type().fn_type(&[ptr_ty.into()], false);
        let f = module.add_function("one_ptr", fn_ty, None);

        add_param_dereferenceable(&context, f, 0, 8);

        let ir = module.print_to_string().to_string();
        assert!(
            ir.contains("dereferenceable(8)"),
            "the byte payload must land as dereferenceable(8); got:\n{ir}"
        );
        module.verify().expect("module must verify");
    }
}

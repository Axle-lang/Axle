//! `@llvm.lifetime.start` / `@llvm.lifetime.end` around stack allocations.
//!
//! The markers let LLVM's stack colouring reuse one slot for two disjoint
//! allocas. Emission is **function-scope**: above the `-O0` floor (no colouring
//! runs there) every [`crate::hir_codegen::ProgramCodegen::entry_slot`] call
//! registers the alloca, `start` follows it in the entry block, and `end` is
//! emitted on the clean-exit chain only
//! ([`crate::hir_codegen::exit::ExitReason`]); throw and `unreachable` paths
//! skip it, LLVM already treating them as an escape. Only a non-escaping alloca
//! is registered, which sema's escape analysis guarantees; the invariant and the
//! lexical-scope limitation are in the lifetime page.
//!
//! The `i64` size is the **exact ABI byte size**, a literal `ConstantInt` (the
//! intrinsic's `immarg` rejects `size_of()`'s `ptrtoint` expression), never the
//! `-1` whole-object sentinel: the exact size lets the colourer pack unequal
//! slots tightly and is never under-reported.

use axle_common::IntBits;

use axle_codegen_llvm_kernel::calls::{CallArgs, FnParams};
use axle_codegen_llvm_kernel::ir::{Context, FnBuilder, Function, IrResult, Pointer};
use axle_codegen_llvm_kernel::module;
use axle_codegen_llvm_kernel::module::Module;
use axle_codegen_llvm_kernel::widths::SignFill;

use crate::labels;

/// One registered alloca: the pointer plus the full padded ABI size of its type
/// (`AbiLayout::abi_size`), computed at the alloca site, which feeds the
/// intrinsic's `i64 size`.
#[derive(Clone, Copy)]
pub(crate) struct LifetimeSlot<'ctx> {
    pub(crate) ptr: Pointer<'ctx>,
    pub(crate) size: u64,
}

/// Fetch or declare a `void(i64, ptr)` lifetime intrinsic; the two markers
/// differ only by `name`.
///
/// # Errors
/// The kernel's [`module::get_or_declare_fn`] drift error when `name` is already
/// declared with another signature.
fn declare_lifetime_intrinsic<'ctx>(
    context: &'ctx Context,
    module: &Module<'ctx>,
    name: &str,
) -> IrResult<Function<'ctx>> {
    let ptr_ty = context.types().pointer();
    let i64_ty = context.types().int(IntBits::B64);
    let signature = FnParams::new()
        .and(i64_ty)
        .and(ptr_ty)
        .fn_type_void(context.types());
    module::get_or_declare_fn(module, name, signature)
}

/// Call the lifetime intrinsic `name` over `slot` at the builder's current
/// position.
fn emit_marker<'ctx>(
    context: &'ctx Context,
    module: &Module<'ctx>,
    fb: FnBuilder<'ctx, '_>,
    name: &str,
    slot: LifetimeSlot<'ctx>,
) -> IrResult<()> {
    let marker = declare_lifetime_intrinsic(context, module, name)?;
    let size = context
        .types()
        .int(IntBits::B64)
        .const_bits(slot.size, SignFill::Zeroed);
    fb.call(
        marker,
        &CallArgs::new().and(size).and(slot.ptr),
        labels::LL_NOOP,
    )?;
    Ok(())
}

/// Emit `llvm.lifetime.start(i64 N, ptr)` at the builder's current position,
/// where `N = slot.size` is the exact ABI byte-size of the allocation.
///
/// # Errors
/// The kernel's, for a drifted declaration or a block that takes no call.
pub(in crate::hir_codegen) fn emit_start<'ctx>(
    context: &'ctx Context,
    module: &Module<'ctx>,
    fb: FnBuilder<'ctx, '_>,
    slot: LifetimeSlot<'ctx>,
) -> IrResult<()> {
    emit_marker(context, module, fb, labels::LL_INTR_LIFETIME_START, slot)
}

/// Emit `llvm.lifetime.end(i64 N, ptr)`. Symmetric counterpart to
/// [`emit_start`].
///
/// # Errors
/// See [`emit_start`].
pub(in crate::hir_codegen) fn emit_end<'ctx>(
    context: &'ctx Context,
    module: &Module<'ctx>,
    fb: FnBuilder<'ctx, '_>,
    slot: LifetimeSlot<'ctx>,
) -> IrResult<()> {
    emit_marker(context, module, fb, labels::LL_INTR_LIFETIME_END, slot)
}

#[cfg(test)]
mod tests {
    use axle_codegen_llvm_kernel::calls::FnParams;

    use super::*;

    /// Count the declarations of `name` in the module.
    fn count_decls(module: &Module<'_>, name: &str) -> usize {
        module.functions().filter(|f| f.name() == name).count()
    }

    #[test]
    fn lifetime_decls_are_idempotent() {
        let context = Context::new();
        let module = context.open_module("lifetime_decl_test");
        for name in [labels::LL_INTR_LIFETIME_START, labels::LL_INTR_LIFETIME_END] {
            let first = declare_lifetime_intrinsic(&context, &module, name).expect("declare");
            let second = declare_lifetime_intrinsic(&context, &module, name).expect("declare");
            assert_eq!(first.name(), second.name());
            assert_eq!(count_decls(&module, name), 1);
        }
    }

    /// `emit_start` / `emit_end` bracket the alloca with a start/end
    /// pair carrying the exact ABI byte-size as a literal `immarg`
    /// operand (`i64 4` for an `i32` slot, not the `-1` sentinel), and
    /// the module verifies.
    #[test]
    fn emit_start_end_uses_exact_abi_size() {
        let context = Context::new();
        let module = context.open_module("lifetime_emit_test");
        let builder = context.open_builder();
        let signature = FnParams::new().fn_type_void(context.types());
        let f = module.declare_function("with_alloca", signature, None);
        let ir = builder.ir();
        ir.position(ir.append_in(f, "entry"));
        let i32_ty = context.types().int(IntBits::B32);
        let slot_ptr = ir.alloca_in_entry(i32_ty, "tmp").expect("alloca");
        let slot = LifetimeSlot {
            ptr: slot_ptr,
            size: 4,
        };
        emit_start(&context, &module, builder.ir(), slot).expect("lifetime.start");
        emit_end(&context, &module, builder.ir(), slot).expect("lifetime.end");
        ir.ret(None).expect("the function returns");

        let ir = module.ir_text();
        assert!(
            ir.contains("llvm.lifetime.start") && ir.contains("llvm.lifetime.end"),
            "both lifetime markers must be emitted; got:\n{ir}"
        );
        assert!(
            ir.contains("i64 4"),
            "size operand must be the exact ABI byte-size (4 for i32); got:\n{ir}"
        );
        assert!(
            !ir.contains("i64 -1"),
            "the -1 whole-allocation sentinel must not be emitted; got:\n{ir}"
        );
        module
            .verify()
            .expect("module with lifetime markers must verify");
    }
}

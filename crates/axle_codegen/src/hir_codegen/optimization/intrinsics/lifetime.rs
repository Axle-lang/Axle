//! `@llvm.lifetime.start` / `@llvm.lifetime.end` intrinsics around
//! stack allocations.
//!
//! Win: the LLVM stack-colouring pass can reuse a single physical
//! slot for two disjoint Axle allocas once
//! it sees the lifetime markers — without them every alloca pins
//! its slot for the function's full duration.
//!
//! ## Coverage
//!
//! Function-scope. Every call to
//! [`crate::hir_codegen::ProgramCodegen::build_entry_alloca`] registers
//! the alloca with the per-function tracker; every clean function
//! exit ([`crate::hir_codegen::exit::ExitReason`]) emits a matching
//! `lifetime.end` for each registered alloca. Throw / unreachable
//! paths skip emission — they're terminators that LLVM treats as
//! escapes anyway, so an extra lifetime.end is redundant.
//!
//! ## Invariant
//!
//! This only ever marks allocas whose address does NOT escape the
//! frame — guaranteed upstream by sema's escape analysis, which
//! routes any escaping value to a non-stack tier before codegen.
//! A `lifetime.end` on a slot whose address has escaped (returned,
//! stored into a live heap object) would make every later access
//! UB, so an escaping slot must never be registered here.
//!
//! ## Limitation
//!
//! Lifetimes are function-scoped, not lexical. A `for { let tmp = … }`
//! allocates `tmp` in the entry block (LLVM idiom) and its
//! `lifetime.end` lands at the function end rather than the closing
//! `}`, so the colourer cannot reuse the slot for a sibling scope.
//! Tightening this requires a HIR-side scope tracker.

use crate::labels;
use axle_codegen_kernel::FnBuilder;
use inkwell::context::Context;
use inkwell::module::Module;
use inkwell::types::BasicTypeEnum;
use inkwell::values::{FunctionValue, PointerValue};
use inkwell::AddressSpace;

// Single source of the intrinsic spellings is `labels::LL_INTR_LIFETIME_*`.
const INTR_LIFETIME_START: &str = labels::LL_INTR_LIFETIME_START;
const INTR_LIFETIME_END: &str = labels::LL_INTR_LIFETIME_END;

/// One registered alloca: the pointer plus the element type whose
/// `size_of()` constant feeds the intrinsic's `i64 size` operand.
#[derive(Clone, Copy)]
pub(crate) struct LifetimeSlot<'ctx> {
    pub(crate) ptr: PointerValue<'ctx>,
    pub(crate) ty: BasicTypeEnum<'ctx>,
}

/// Idempotently fetch / declare a `void(i64, ptr)` lifetime intrinsic
/// (`llvm.lifetime.start.p0` / `.end.p0`) on the module. Both markers
/// share the exact same signature, so `intr_start` / `intr_end` differ
/// only by the symbol `name`.
fn declare_lifetime_intrinsic<'ctx>(
    context: &'ctx Context,
    module: &Module<'ctx>,
    name: &str,
) -> FunctionValue<'ctx> {
    if let Some(f) = module.get_function(name) {
        return f;
    }
    let ptr_ty = context.ptr_type(AddressSpace::default());
    let i64_ty = context.i64_type();
    let void_ty = context.void_type();
    let fn_ty = void_ty.fn_type(&[i64_ty.into(), ptr_ty.into()], false);
    module.add_function(name, fn_ty, None)
}

/// Idempotently fetch / declare the `llvm.lifetime.start.p0`
/// intrinsic on the module.
fn intr_start<'ctx>(context: &'ctx Context, module: &Module<'ctx>) -> FunctionValue<'ctx> {
    declare_lifetime_intrinsic(context, module, INTR_LIFETIME_START)
}

/// Idempotently fetch / declare the `llvm.lifetime.end.p0`
/// intrinsic on the module.
fn intr_end<'ctx>(context: &'ctx Context, module: &Module<'ctx>) -> FunctionValue<'ctx> {
    declare_lifetime_intrinsic(context, module, INTR_LIFETIME_END)
}

/// Emit `llvm.lifetime.start(i64 -1, ptr)` at the builder's current
/// position. The size operand uses LLVM's "whole allocation" sentinel
/// (`-1`) — `BasicTypeEnum::size_of()` returns a `ptrtoint(GEP)`
/// constant expression which the intrinsic's `immarg i64` operand
/// rejects. Stack-colouring still benefits from the `-1` form: the
/// pass uses lifetime markers to bound *when* the slot is live, not
/// to know its exact size.
pub(in crate::hir_codegen) fn emit_start<'ctx>(
    context: &'ctx Context,
    module: &Module<'ctx>,
    fb: FnBuilder<'ctx, '_>,
    slot: LifetimeSlot<'ctx>,
) {
    let f = intr_start(context, module);
    // Size operand `-1` is LLVM's "whole allocation" sentinel.
    let size = context.i64_type().const_int(u64::MAX, true);
    // Builder error is swallowed by design: lifetime markers are a
    // pure stack-colouring hint to LLVM. A failure to emit one
    // pessimises layout but cannot produce incorrect code, so we
    // never want to abort compilation over it.
    let _ = fb.call(f, &[size.into(), slot.ptr.into()], labels::LL_NOOP);
    // `slot.ty` is part of the public signature; bind it so the
    // unused-arg lint stays quiet when the size-of path is dropped.
    let _: BasicTypeEnum<'_> = slot.ty;
}

/// Emit `llvm.lifetime.end(i64 -1, ptr)`. Symmetric counterpart to
/// [`emit_start`].
pub(in crate::hir_codegen) fn emit_end<'ctx>(
    context: &'ctx Context,
    module: &Module<'ctx>,
    fb: FnBuilder<'ctx, '_>,
    slot: LifetimeSlot<'ctx>,
) {
    let f = intr_end(context, module);
    let size = context.i64_type().const_int(u64::MAX, true);
    // See `emit_start` for why the builder error is swallowed.
    let _ = fb.call(f, &[size.into(), slot.ptr.into()], labels::LL_NOOP);
    let _: BasicTypeEnum<'_> = slot.ty;
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Count the declarations of `name` in the module.
    fn count_decls(module: &Module<'_>, name: &str) -> usize {
        let mut count = 0;
        let mut it = module.get_first_function();
        while let Some(f) = it {
            if f.get_name().to_string_lossy() == name {
                count += 1;
            }
            it = f.get_next_function();
        }
        count
    }

    #[test]
    fn lifetime_decls_are_idempotent() {
        let context = Context::create();
        let module = context.create_module("lifetime_decl_test");
        let s1 = intr_start(&context, &module);
        let s2 = intr_start(&context, &module);
        let e1 = intr_end(&context, &module);
        let e2 = intr_end(&context, &module);
        assert_eq!(s1.get_name(), s2.get_name());
        assert_eq!(e1.get_name(), e2.get_name());
        assert_eq!(count_decls(&module, INTR_LIFETIME_START), 1);
        assert_eq!(count_decls(&module, INTR_LIFETIME_END), 1);
    }

    /// `emit_start` / `emit_end` use the `-1` whole-allocation
    /// sentinel and bracket the alloca with a start/end pair. The
    /// printed IR carries the `i64 -1` operand and the module verifies.
    #[test]
    fn emit_start_end_uses_whole_allocation_sentinel() {
        let context = Context::create();
        let module = context.create_module("lifetime_emit_test");
        let builder = context.create_builder();
        let void_ty = context.void_type();
        let f = module.add_function("with_alloca", void_ty.fn_type(&[], false), None);
        let entry = context.append_basic_block(f, "entry");
        builder.position_at_end(entry);
        let i32_ty = context.i32_type();
        let slot_ptr = builder.build_alloca(i32_ty, "tmp").expect("alloca");
        let slot = LifetimeSlot {
            ptr: slot_ptr,
            ty: i32_ty.into(),
        };
        emit_start(&context, &module, FnBuilder::new(&context, &builder), slot);
        emit_end(&context, &module, FnBuilder::new(&context, &builder), slot);
        builder.build_return(None).expect("build_return");

        let ir = module.print_to_string().to_string();
        assert!(
            ir.contains("llvm.lifetime.start") && ir.contains("llvm.lifetime.end"),
            "both lifetime markers must be emitted; got:\n{ir}"
        );
        assert!(
            ir.contains("i64 -1"),
            "size operand must be the -1 whole-allocation sentinel; got:\n{ir}"
        );
        module
            .verify()
            .expect("module with lifetime markers must verify");
    }
}

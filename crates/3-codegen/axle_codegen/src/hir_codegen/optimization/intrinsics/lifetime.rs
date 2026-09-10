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
//! [`crate::hir_codegen::ProgramCodegen::entry_slot`] registers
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

use inkwell::context::Context;
use inkwell::module::Module;
use inkwell::values::{FunctionValue, PointerValue};

use axle_codegen_kernel::calls::{CallArgs, FnParams};
use axle_codegen_kernel::ir::{FnBuilder, IrResult};
use axle_codegen_kernel::module;
use axle_codegen_kernel::types;

use crate::labels;

// Single source of the intrinsic spellings is `labels::LL_INTR_LIFETIME_*`.
const INTR_LIFETIME_START: &str = labels::LL_INTR_LIFETIME_START;
const INTR_LIFETIME_END: &str = labels::LL_INTR_LIFETIME_END;

/// One registered alloca: the pointer plus the exact ABI size (in
/// bytes) of the allocated type, which feeds the intrinsic's
/// `i64 size` operand. The size is the full padded allocation the
/// alloca reserves (`AbiLayout::abi_size` off the module's pinned
/// datalayout), computed at the alloca site where the type is known.
#[derive(Clone, Copy)]
pub(crate) struct LifetimeSlot<'ctx> {
    pub(crate) ptr: PointerValue<'ctx>,
    pub(crate) size: u64,
}

/// Idempotently fetch / declare a `void(i64, ptr)` lifetime intrinsic
/// (`llvm.lifetime.start.p0` / `.end.p0`) on the module. Both markers
/// share the exact same signature, so `intr_start` / `intr_end` differ
/// only by the symbol `name`.
///
/// # Errors
/// Surfaces the kernel's [`module::get_or_declare_fn`] drift error when `name`
/// is already declared with a signature other than `void(i64, ptr)`.
fn declare_lifetime_intrinsic<'ctx>(
    context: &'ctx Context,
    module: &Module<'ctx>,
    name: &str,
) -> IrResult<FunctionValue<'ctx>> {
    let ptr_ty = types::opaque_ptr_type(context);
    let i64_ty = context.i64_type();
    let signature = FnParams::new()
        .and(i64_ty)
        .and(ptr_ty)
        .fn_type_void(context);
    module::get_or_declare_fn(module, name, signature)
}

/// Idempotently fetch / declare the `llvm.lifetime.start.p0`
/// intrinsic on the module.
fn intr_start<'ctx>(
    context: &'ctx Context,
    module: &Module<'ctx>,
) -> IrResult<FunctionValue<'ctx>> {
    declare_lifetime_intrinsic(context, module, INTR_LIFETIME_START)
}

/// Idempotently fetch / declare the `llvm.lifetime.end.p0`
/// intrinsic on the module.
fn intr_end<'ctx>(context: &'ctx Context, module: &Module<'ctx>) -> IrResult<FunctionValue<'ctx>> {
    declare_lifetime_intrinsic(context, module, INTR_LIFETIME_END)
}

/// Emit `llvm.lifetime.start(i64 N, ptr)` at the builder's current
/// position, where `N = slot.size` is the exact ABI byte-size of the
/// allocation. A literal `ConstantInt` — unlike `size_of()`'s
/// `ptrtoint(GEP)` constant expression — is accepted by the
/// intrinsic's `immarg i64` operand. The exact size lets stack
/// colouring pack differently-sized slots tightly, and is always
/// sound: it is the full allocation the alloca reserves, never
/// under-reported.
pub(in crate::hir_codegen) fn emit_start<'ctx>(
    context: &'ctx Context,
    module: &Module<'ctx>,
    fb: FnBuilder<'ctx, '_>,
    slot: LifetimeSlot<'ctx>,
) {
    // Declaration drift is swallowed for the same reason as the builder
    // error below: a lifetime marker is a pure stack-colouring hint, so a
    // failure to emit one pessimises layout but cannot produce incorrect
    // code — never a reason to abort compilation.
    let Ok(f) = intr_start(context, module) else {
        return;
    };
    let size = context.i64_type().const_int(slot.size, false);
    // Builder error is swallowed by design: lifetime markers are a
    // pure stack-colouring hint to LLVM. A failure to emit one
    // pessimises layout but cannot produce incorrect code, so we
    // never want to abort compilation over it.
    let _ = fb.call(f, &CallArgs::new().and(size).and(slot.ptr), labels::LL_NOOP);
}

/// Emit `llvm.lifetime.end(i64 N, ptr)`. Symmetric counterpart to
/// [`emit_start`].
pub(in crate::hir_codegen) fn emit_end<'ctx>(
    context: &'ctx Context,
    module: &Module<'ctx>,
    fb: FnBuilder<'ctx, '_>,
    slot: LifetimeSlot<'ctx>,
) {
    // See `emit_start` for why a declaration-drift error is swallowed.
    let Ok(f) = intr_end(context, module) else {
        return;
    };
    let size = context.i64_type().const_int(slot.size, false);
    // See `emit_start` for why the builder error is swallowed.
    let _ = fb.call(f, &CallArgs::new().and(size).and(slot.ptr), labels::LL_NOOP);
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
        let s1 = intr_start(&context, &module).expect("declare lifetime.start");
        let s2 = intr_start(&context, &module).expect("declare lifetime.start");
        let e1 = intr_end(&context, &module).expect("declare lifetime.end");
        let e2 = intr_end(&context, &module).expect("declare lifetime.end");
        assert_eq!(s1.get_name(), s2.get_name());
        assert_eq!(e1.get_name(), e2.get_name());
        assert_eq!(count_decls(&module, INTR_LIFETIME_START), 1);
        assert_eq!(count_decls(&module, INTR_LIFETIME_END), 1);
    }

    /// `emit_start` / `emit_end` bracket the alloca with a start/end
    /// pair carrying the exact ABI byte-size as a literal `immarg`
    /// operand (`i64 4` for an `i32` slot, not the `-1` sentinel), and
    /// the module verifies.
    #[test]
    fn emit_start_end_uses_exact_abi_size() {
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
            size: 4,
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
            ir.contains("i64 4"),
            "size operand must be the exact ABI byte-size (4 for i32); got:\n{ir}"
        );
        assert!(
            !ir.contains("i64 -1"),
            "the -1 whole-allocation sentinel must no longer be emitted; got:\n{ir}"
        );
        module
            .verify()
            .expect("module with lifetime markers must verify");
    }
}

//! `@llvm.memcpy.inline` emission helper — one half of the inline-copy
//! contract [`super`] states.
//!
//! Used for array-slice copies whose total byte count folds to a
//! small literal (≤ [`MEMCPY_INLINE_MAX_BYTES`](axle_common::limits::MEMCPY_INLINE_MAX_BYTES)).
//! Larger constant sizes stay on the regular `build_memcpy` path so LLVM keeps
//! the choice between inline and libc call based on its own heuristic.
//!
//! # Entry invariants, and which of them anybody holds
//!
//! `@llvm.memcpy.inline` carries two preconditions, and they are discharged
//! very differently:
//!
//! * **The byte count fits the ceiling.** Held by sema:
//!   `hir_passes::array_idioms::recognise::pick_bulk_mode` answers
//!   `ArrayBulkMode::RuntimeIntrinsic` for any total past
//!   `MEMCPY_INLINE_MAX_BYTES`, so an `Inline { bytes }` stamp is the ceiling
//!   already checked. Nothing re-checks it here (CONV-001).
//! * **The two regions do not overlap.** Held by nobody, in the sense the
//!   intrinsic means it. Overlap is LLVM UB on this intrinsic and on plain
//!   `@llvm.memcpy` alike, and the only screen is `loops::idiom`'s
//!   `is_same_buffer`, which compares the two resolved base pointers by **SSA
//!   identity** — so two locals bound to one buffer read as distinct and the
//!   copy is emitted. What keeps that from being a live miscompile is a
//!   property of the caller rather than of this door: both sides are addressed
//!   from the *same* range, so the two regions are either disjoint or exactly
//!   equal, and a `memcpy` of a region onto itself lowers to a load and a store
//!   of the bytes it already holds. A caller that ever offsets one side
//!   independently would create the partial overlap this argument does not
//!   cover.

use axle_common::IntBits;

use axle_codegen_kernel::annotate::{self, ProvenAlignment};
use axle_codegen_kernel::calls::{CallArgs, FnParams};
use axle_codegen_kernel::ir::{Context, Function, Pointer};
use axle_codegen_kernel::module::{self, Module};

use crate::error::CodegenError;
use crate::hir_codegen::ProgramCodegen;
use crate::labels;

/// LLVM symbol for the `i64`-length `@llvm.memcpy.inline` intrinsic —
/// the single source of the spelling is [`labels::LL_INTR_MEMCPY_INLINE_I64`].
const INTR_MEMCPY_INLINE: &str = labels::LL_INTR_MEMCPY_INLINE_I64;

/// Idempotently fetch / declare `@llvm.memcpy.inline.p0.p0.i64` on
/// the module.
///
/// # Errors
/// Surfaces the kernel's [`module::get_or_declare_fn`] drift error when the
/// intrinsic is already declared with a signature other than
/// `void(ptr, ptr, i64, i1)`.
fn intr_memcpy_inline<'ctx>(
    context: &'ctx Context,
    module: &Module<'ctx>,
) -> Result<Function<'ctx>, CodegenError> {
    let ptr_ty = context.types().pointer();
    let i64_ty = context.types().int(IntBits::B64);
    let i1_ty = context.types().bool();
    let signature = FnParams::new()
        .and(ptr_ty)
        .and(ptr_ty)
        .and(i64_ty)
        .and(i1_ty)
        .fn_type_void(context.types());
    Ok(module::get_or_declare_fn(
        module,
        INTR_MEMCPY_INLINE,
        signature,
    )?)
}

/// Emit `call void @llvm.memcpy.inline(ptr align A %dst, ptr align A
/// %src, i64 N, i1 false)` at the builder's current position.
///
/// Both preconditions — the byte ceiling and non-overlap — are the caller's,
/// and the module header says who actually holds each and how far.
///
/// `alignment` is the proof the array-element layout helper minted for the
/// element; this door carries it rather than re-minting it.
pub(in crate::hir_codegen) fn emit_memcpy_inline<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    dst: Pointer<'ctx>,
    src: Pointer<'ctx>,
    len: u64,
    alignment: ProvenAlignment,
) -> Result<(), CodegenError> {
    let memcpy_fn = intr_memcpy_inline(cg.context, &cg.mcg.module)?;
    let len_v = cg
        .ir()
        .const_exact(cg.types().int(IntBits::B64), i128::from(len))?;
    let is_volatile = cg.const_bool(false);
    let site = cg.ir().call(
        memcpy_fn,
        &CallArgs::new()
            .and(dst)
            .and(src)
            .and(len_v)
            .and(is_volatile),
        labels::LL_NOOP,
    )?;
    // Stamp `align(N)` on the two pointer args so LLVM's lowering
    // can widen the inlined load+store pair to a vector store. The
    // attribute is rejected for `align <= 1`, where the default ABI
    // alignment already applies.
    if alignment.bytes() > 1 {
        annotate::apply_call_param_align(cg.types(), site, alignment, 0);
        annotate::apply_call_param_align(cg.types(), site, alignment, 1);
    }
    // An inlined `memcpy` writes memory like any other, so it invalidates what
    // was cached through it — the same duty `memset_buffer` carries for the
    // library form, discharged here because this one emits its own call.
    cg.invalidate_loads_through_buffer();
    Ok(())
}

#[cfg(test)]
mod tests {
    use axle_hir::stdlib_metadata::StdlibMetadata;
    use axle_hir::HirProgram;

    use axle_codegen_kernel::ir::Context;

    use super::*;
    use crate::hir_codegen::{CodegenOptions, ProgramCodegen};

    /// The element proof the emitter carries in production, minted here from a
    /// literal for the fixtures below.
    fn claim(bytes: u32) -> ProvenAlignment {
        ProvenAlignment::claim(bytes).expect("a power of two is a claimable alignment")
    }

    /// Build a bare `ProgramCodegen` with the builder positioned in a
    /// fresh `void()` function entry block, plus two alloca'd
    /// pointers usable as memcpy dst / src.
    fn cg_with_two_ptrs<'ctx, 'hir>(
        context: &'ctx Context,
        hir: &'hir HirProgram,
    ) -> (ProgramCodegen<'ctx, 'hir>, Pointer<'ctx>, Pointer<'ctx>) {
        let cg = ProgramCodegen::new_with_opts(
            context,
            "memcpy_inline_emit_test",
            StdlibMetadata::empty(),
            hir,
            CodegenOptions::default(),
        )
        .expect("ProgramCodegen::new_with_opts must succeed");
        let f = cg.mcg.module.declare_function(
            "probe",
            FnParams::new().fn_type_void(context.types()),
            None,
        );
        let entry = cg.ir().append_in(f, "entry");
        cg.ir().position(entry);
        let i64_ty = context.types().int(IntBits::B64);
        let dst = cg.ir().alloca_in_entry(i64_ty, "dst").expect("alloca dst");
        let src = cg.ir().alloca_in_entry(i64_ty, "src").expect("alloca src");
        (cg, dst, src)
    }

    /// `align = 8` stamps `align 8` on both pointer args; the module
    /// must still verify.
    #[test]
    fn align_above_one_is_attached_on_both_params() {
        let context = Context::new();
        let hir = HirProgram::default();
        let (mut cg, dst, src) = cg_with_two_ptrs(&context, &hir);
        emit_memcpy_inline(&mut cg, dst, src, 8, claim(8)).expect("emit must succeed");
        cg.ir().ret(None).expect("terminate probe");
        let ir = cg.mcg.module.ir_text();
        let align_hits = ir.matches("align 8").count();
        assert!(
            align_hits >= 2,
            "align 8 must be stamped on both memcpy params; got:\n{ir}"
        );
        cg.mcg.module.verify().expect("module must verify");
    }

    /// `align = 1` is below the threshold: no `align` attribute is
    /// attached (the default ABI alignment already applies).
    #[test]
    fn align_of_one_attaches_no_attribute() {
        let context = Context::new();
        let hir = HirProgram::default();
        let (mut cg, dst, src) = cg_with_two_ptrs(&context, &hir);
        emit_memcpy_inline(&mut cg, dst, src, 4, claim(1)).expect("emit must succeed");
        cg.ir().ret(None).expect("terminate probe");
        let ir = cg.mcg.module.ir_text();
        // The memcpy.inline call must be present but carry no `align`
        // param attribute.
        assert!(
            ir.contains("llvm.memcpy.inline"),
            "the intrinsic call must be emitted; got:\n{ir}"
        );
        assert!(
            !ir.contains("align 1"),
            "align <= 1 must not stamp an align attribute; got:\n{ir}"
        );
        cg.mcg.module.verify().expect("module must verify");
    }

    #[test]
    fn declaration_is_idempotent() {
        let context = Context::new();
        let module = context.open_module("memcpy_inline_test");
        let f1 = intr_memcpy_inline(&context, &module).expect("declare memcpy.inline");
        let f2 = intr_memcpy_inline(&context, &module).expect("declare memcpy.inline");
        assert_eq!(f1.name(), f2.name());
        // Module carries exactly one declaration.
        let count = module
            .functions()
            .filter(|f| f.name() == INTR_MEMCPY_INLINE)
            .count();
        assert_eq!(count, 1);
    }
}

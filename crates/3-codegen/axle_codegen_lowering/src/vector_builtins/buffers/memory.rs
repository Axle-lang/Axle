//! Memory ops: `Load` / `Store` — typed `<NxT>` access at `&buf[i]`,
//! aligned to the **element**, not to the vector — and `StoreCompressed`,
//! which writes only the lanes a mask selects.
//!
//! Both reuse `crate::mem::compute_index_gep` so static (`T[N]`)
//! and dynamic (`T[]`) backing storage are handled exactly like a scalar
//! `buf[i]` access.
//!
//! ### Alignment — the element's, not the vector's
//!
//! The access states `align gcd(align(base), sizeof(elem))`. A `<4 x i32>` at
//! `&buf[i]` addresses element `i`, so only the element's alignment is
//! guaranteed; claiming the 16-byte vector alignment would break once `i` is
//! odd. An `i8x16` load over the SwissTable's `i8[]` control bytes therefore
//! reads `align 1`, by the formula and not a carve-out.
//!
//! Both ops write it through `Instruction::set_alignment`, which takes a
//! [`ProvenAlignment`]: a site may lower the alignment, never raise it past what
//! the address proves. The element alignment comes from `elem_alignment`, the
//! ABI alignment capped at what every allocating tier guarantees.
//!
//! `load` / `store` also carry the element type's `!tbaa` tag (`AliasTag`);
//! `storeCompressed` is an intrinsic call and carries none. The formula and the
//! tag are developed in the optimisation metadata page.
//!
//! ## Unchecked-access contract
//!
//! The ops address the buffer through `IndexAccess::unguarded`, whose policy is
//! `BoundsCheckPolicy::Elided`: a single-element check against `i` would not
//! cover lanes `i+1..i+L` anyway. The missing guard is not a codegen shape
//! decision. A user-written `load` / `store` / `storeCompressed` is unchecked at
//! the language level, and `auto_vectorize` keeps every guard its scalar loop
//! carried (`hir_passes::loops::auto_vectorize::bounds`), so `Elided`
//! transcribes the caller's verified precondition.

use axle_hir_core::vector::VectorShape;
use axle_hir_core::verdict::AccessBytes;

use axle_hir::expr::HirExpr;

use axle_codegen_llvm_kernel::annotate::ProvenAlignment;
use axle_codegen_llvm_kernel::calls::CallArgs;
use axle_codegen_llvm_kernel::compare::IntCmp;
use axle_codegen_llvm_kernel::ir::{Instruction, Value};
use axle_codegen_llvm_kernel::{downcast, module};

use crate::aggregates::array::elem_alignment;
use crate::error::{internal_err, msg, CodegenError};
use crate::labels;
use crate::mem::{compute_index_gep, GepPlan, IndexAccess};
use crate::optimization::tbaa::AliasTag;
use crate::vector_builtins::{vec_llvm_ty, LaneBuffer, ProgramCodegen};

/// The alignment a `<L x T>` access at a free element index `i` is entitled
/// to: the element's own, per the module `//!`.
fn lane_align(
    cg: &ProgramCodegen<'_, '_>,
    shape: VectorShape,
) -> Result<ProvenAlignment, CodegenError> {
    elem_alignment(cg, &shape.elem.to_hir_type())
}

/// Element-aligns a lane `access` and, when `bytes` lets it state their type,
/// tags it with the element's alias class — the module `//!`'s two sections.
pub(in crate::vector_builtins) fn settle_lane_access<'ctx>(
    cg: &mut ProgramCodegen<'ctx, '_>,
    shape: VectorShape,
    access: Instruction<'ctx>,
    bytes: AccessBytes,
) -> Result<(), CodegenError> {
    if !access.set_alignment(lane_align(cg, shape)?) {
        return Err(internal_err(msg::VECTOR_BUILTIN_ALIGN_OVERRIDE_FAILED));
    }

    if AliasTag::of(bytes).states_the_bytes() {
        cg.mcg
            .tbaa
            .attach_lane_access(access, &shape.elem.to_hir_type())?;
    }

    Ok(())
}

/// `Tx<L>.load(buf, i)` — typed `<L x T>` load at `&buf[i]`.
pub(in crate::vector_builtins) fn lower_load<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    shape: VectorShape,
    args: &[HirExpr],
    buffer: LaneBuffer,
) -> Result<Value<'ctx>, CodegenError> {
    if args.len() != 2 {
        return Err(internal_err(msg::VECTOR_BUILTIN_ARITY_LEAKED_PAST_SEMA));
    }

    let buf = &args[0];
    let idx = &args[1];

    // `load(buf, i)` reads L lanes from `i`: a single-element guard would be
    // wrong and the intrinsic is unchecked.
    let access = IndexAccess::unguarded(buf, idx, buffer.len_source);
    let plan = GepPlan::read(labels::LL_VEC_GEP, labels::LL_VEC_GEP);

    // The bare pointer, and the type is restated on purpose: a lane load reads
    // `N` elements through an address that describes one. That reinterpretation
    // is the builtin's whole contract, so it is the one place a width other than
    // the address's is the right question — `load_at` would ask the wrong one.
    let gep = compute_index_gep(cg, access, plan)?.ptr();
    let vec_ty = vec_llvm_ty(cg, shape)?;
    let loaded = cg.ir().load(vec_ty, gep, labels::LL_VEC_LOAD)?;
    let inst = loaded
        .instruction()
        .ok_or_else(|| internal_err(msg::VECTOR_BUILTIN_NO_BASIC_VALUE))?;
    settle_lane_access(cg, shape, inst, buffer.bytes)?;
    Ok(loaded.into())
}

/// `Tx<L>.store(buf, i, v)` — typed `<L x T>` store at `&buf[i]`.
/// Returns `Unit` (lowered as the `i8` constant zero).
pub(in crate::vector_builtins) fn lower_store<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    shape: VectorShape,
    args: &[HirExpr],
    buffer: LaneBuffer,
) -> Result<Value<'ctx>, CodegenError> {
    if args.len() != 3 {
        return Err(internal_err(msg::VECTOR_BUILTIN_ARITY_LEAKED_PAST_SEMA));
    }

    let buf = &args[0];
    let idx = &args[1];
    let val_expr = &args[2];

    // Unchecked: `store(buf, i, v)` writes L lanes from `i` (see load).
    let access = IndexAccess::unguarded(buf, idx, buffer.len_source);

    // A store: the lanes must land in the buffer, not in a copy of it.
    let plan = GepPlan::place(labels::LL_VEC_GEP, labels::LL_VEC_GEP);

    // The bare pointer, for the reason the lane load takes one: `N` lanes are
    // written through an address that describes one element.
    let gep = compute_index_gep(cg, access, plan)?.ptr();
    let val = cg.lower_expr(val_expr)?;
    let inst = cg.ir().store(gep, val)?;
    settle_lane_access(cg, shape, inst, buffer.bytes)?;

    // Store returns `Unit`, so value-flow stays uniform with scalar statements.
    Ok(cg.unit_placeholder())
}

/// `v.storeCompressed(buf, i, mask)` — the lanes of `v` whose `mask` lane is
/// non-zero, stored one after another from `&buf[i]` through
/// `llvm.masked.compressstore`. Args `[buf, idx, mask, v]`. Unchecked, on the
/// contract `store` follows; nothing past the selected lanes is written.
pub(in crate::vector_builtins) fn lower_store_compressed<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    shape: VectorShape,
    args: &[HirExpr],
    buffer: LaneBuffer,
) -> Result<Value<'ctx>, CodegenError> {
    let [buf, idx, mask, val] = args else {
        return Err(internal_err(msg::VECTOR_BUILTIN_ARITY_LEAKED_PAST_SEMA));
    };

    let access = IndexAccess::unguarded(buf, idx, buffer.len_source);
    let plan = GepPlan::place(labels::LL_VEC_GEP, labels::LL_VEC_GEP);
    let gep = compute_index_gep(cg, access, plan)?.ptr();
    let mask = downcast::expect_vector(cg.lower_expr(mask)?, msg::COMPRESS_MASK_IS_A_VECTOR)?;
    let selected = cg.ir().vector_int_compare(
        IntCmp::Ne,
        mask,
        mask.repr().const_zero(),
        labels::LL_VEC_STORE_COMPRESSED_MASK,
    )?;
    let lanes = downcast::expect_vector(cg.lower_expr(val)?, msg::COMPRESSED_VALUE_IS_A_VECTOR)?;
    let name = module::vector_intrinsic_symbol(
        labels::LL_INTR_COMPRESS_STORE,
        shape.lanes,
        shape.elem.bit_tag(),
    );
    let call_args = CallArgs::new().and(lanes).and(gep).and(selected);
    let signature = call_args.fn_type_void(cg.types())?;
    let store = cg.declare_shaped_fn(&name, signature)?;
    cg.ir().call(store, &call_args, labels::LL_NOOP)?;
    Ok(cg.unit_placeholder())
}

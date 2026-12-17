//! `GatherAddresses` — the lanes read through `L` independent raw addresses.
//!
//! Sema built the op from a literal vector list whose every lane was a call to a
//! function that does one raw read (`hir_passes::idioms::gather_addresses`).
//! Codegen evaluates every address, turns each into a pointer, then reads the
//! lanes one of two ways, chosen by the function's tier through the same
//! [`GatherForm`] the buffer gather reads:
//!
//! | Function's tier | Lowers to |
//! |---|---|
//! | `X86V3`, `X86V4`, or a build whose target has AVX2 | `llvm.masked.gather` over the vector of lane pointers, every lane on |
//! | anything else | one unaligned element load and one `insertelement` per lane |
//!
//! There is no guard on either path: a raw address is the program's claim that
//! the bytes are there, and each lane stands for the unaligned load the raw
//! dereference it replaces would have been. The access carries no alias tag for
//! the same reason a raw dereference carries none.

use axle_common::IntBits;
use axle_hir_core::vector::VectorShape;

use axle_hir::expr::HirExpr;

use axle_codegen_llvm_kernel::ir::{Pointer, Value};
use axle_codegen_llvm_kernel::widths::SignFill;

use super::gather::{gather_intrinsic, GatherForm};
use crate::error::{internal_err, msg, CodegenError};
use crate::labels;
use crate::vector_builtins::{vec_llvm_ty, ProgramCodegen};

/// `gatherAddresses(a0, …, a{L-1})` — args are the lane addresses, `i64` each.
pub(in crate::vector_builtins) fn lower_gather_addresses<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    shape: VectorShape,
    args: &[HirExpr],
) -> Result<Value<'ctx>, CodegenError> {
    if args.len() != shape.lanes as usize {
        return Err(internal_err(msg::VECTOR_BUILTIN_ARITY_LEAKED_PAST_SEMA));
    }

    let pointer_ty = cg.pointer_type();
    let mut pointers = Vec::with_capacity(args.len());
    for arg in args {
        let address = cg
            .lower_expr(arg)?
            .as_int()
            .ok_or_else(|| internal_err(msg::GATHER_RAW_ADDRESS_NOT_AN_INTEGER))?;
        pointers.push(cg.ir().int_to_ptr(
            address,
            pointer_ty,
            labels::LL_VEC_GATHER_RAW_ADDRESS,
        )?);
    }

    match GatherForm::of_current_function(cg) {
        GatherForm::Intrinsic => gather_intrinsic(cg, shape, &pointers),
        GatherForm::LaneLoads => unaligned_lane_loads(cg, shape, &pointers),
    }
}

/// One unaligned element load per lane, inserted in lane order, for a target
/// with no gather instruction.
fn unaligned_lane_loads<'ctx, 'hir>(
    cg: &ProgramCodegen<'ctx, 'hir>,
    shape: VectorShape,
    pointers: &[Pointer<'ctx>],
) -> Result<Value<'ctx>, CodegenError> {
    let vec_ty = vec_llvm_ty(cg, shape)?;
    let index_ty = cg.types().int(IntBits::B32);
    let mut gathered = vec_ty.poison();

    for (lane, pointer) in pointers.iter().enumerate() {
        let loaded =
            cg.ir()
                .load_unaligned(vec_ty.element(), *pointer, labels::LL_VEC_GATHER_LANE)?;
        let at = cg.ir().const_bits(index_ty, lane as u64, SignFill::Zeroed);
        gathered = cg
            .ir()
            .insert_element(gathered, loaded, at, labels::LL_VEC_LITERAL)?;
    }

    Ok(gathered.into())
}

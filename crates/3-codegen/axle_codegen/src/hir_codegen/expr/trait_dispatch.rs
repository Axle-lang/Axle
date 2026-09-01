//! RTTI-backed trait method dispatch.
//!
//! Lowers a `HirCallTarget::TraitMethod { trait_id, method_index }`
//! call. Sema typed the receiver as the trait and resolved the call to
//! the `method_index`-th slot of the trait contract; the concrete body
//! is selected here at runtime by the receiver's `__type_id`.
//!
//! The receiver is a plain object pointer (no fat pointer, zero ABI
//! change). A throwable class lays its exception header ahead of the
//! `__type_id`, shifting the tag off offset 0; sema's E0609 gate
//! (`hir_checks::trait_conformance`) forbids a throwable class from
//! implementing a trait, so every implementer that can flow into a
//! trait-typed slot is a normal class whose tag IS the leading header
//! word at offset 0 (see `rtti_tag`). We load that word and `switch` on
//! it to the concrete `FunctionId` for each implementing class, read
//! from `program.trait_dispatch_rows[(trait, class)][method_index]` (filled
//! by sema's `trait_dispatch_rows` analysis). Conformance makes the switch
//! exhaustive over the implementors; its default arm aborts through the
//! canonical `axle_panic_msg` helper should the table ever drift from
//! the live class set, rather than emitting LLVM `unreachable` UB.

use super::ProgramCodegen;
use crate::error::{internal_err, msg, CodegenError};
use crate::hir_codegen::ctx::llvm_helpers;
use crate::hir_codegen::exceptions;
use crate::hir_codegen::expr::args;
use crate::hir_codegen::read;
use crate::hir_codegen::runtime::call_builder;
use crate::labels;
use axle_codegen_kernel::expect_int;
use axle_codegen_kernel::Addr;
use axle_hir::{CallEffect, FunctionId, HirExpr, HirType, TypeId};
use inkwell::values::BasicValueEnum;

/// Lower a trait method call. `args[0]` is the receiver (the object
/// whose `__type_id` selects the body); the remaining args are the
/// user-visible arguments, already in contract order.
pub(in crate::hir_codegen) fn lower<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    trait_id: TypeId,
    method_index: u32,
    args: &[HirExpr],
    result_ty: &HirType,
    effect: &CallEffect,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    let rows = read::class::trait_dispatch_rows(cg, trait_id, method_index);
    if rows.is_empty() {
        // Sema accepts a trait call only when at least one concrete
        // class implements it; an empty dispatch table means the
        // `trait_dispatch_rows` analysis and the type checker drifted.
        return Err(internal_err(msg::TRAIT_DISPATCH_NO_IMPLEMENTORS));
    }

    // Lower the call args once (the receiver plus the user args); every
    // case calls the same argument values, only the callee differs.
    let lowered = args::lower_args(cg, args, args::ArgProofs::Stamped(effect))?;
    // The receiver is the most likely value to have been mis-shaped by
    // an upstream arg wrap, so guard the pointer category explicitly
    // (mirroring the guarded receiver matches in `match_expr`) instead
    // of letting inkwell's `into_pointer_value` panic on a mismatch.
    let recv_ptr = match lowered
        .first()
        .ok_or_else(|| internal_err(msg::TRAIT_DISPATCH_NO_RECEIVER))?
    {
        inkwell::values::BasicMetadataValueEnum::PointerValue(p) => *p,
        _ => return Err(internal_err(msg::TRAIT_DISPATCH_RECEIVER_NOT_PTR)),
    };

    // Sema's E0609 gate forbids a throwable class from implementing a
    // trait, so every implementer is a normal (header) class whose
    // `__type_id` is the leading i32 at offset 0 (a throwable class
    // would prepend its exception header and shift the tag). Read it
    // directly off the object pointer.
    let i32_ty = cg.context.i32_type();
    let tag = expect_int(
        cg.ir().load(i32_ty, recv_ptr, labels::LL_TRAIT_TAG_LOAD)?,
        "trait dispatch receiver __type_id loads as an i32",
    )?;

    let current_fn = cg.current_function()?;
    let merge_bb = cg
        .ir()
        .append_in(current_fn, labels::LL_TRAIT_DISPATCH_MERGE);
    let default_bb = cg
        .ir()
        .append_in(current_fn, labels::LL_TRAIT_DISPATCH_DEFAULT);

    // A non-Unit result is funnelled through a slot the cases store into
    // and the merge reads back, sidestepping a phi over the case blocks.
    let result_llvm = cg.mcg.type_mapper.map(result_ty)?;
    let slot = match result_ty {
        HirType::Unit => None,
        _ => Some(cg.build_entry_alloca(result_llvm, labels::LL_TRAIT_DISPATCH_SLOT)?),
    };

    // One case block per implementing class, in `rows` order.
    let case_blocks: Vec<(inkwell::basic_block::BasicBlock<'ctx>, FunctionId)> = rows
        .iter()
        .enumerate()
        .map(|(i, (_, fid))| {
            (
                cg.ir().append_in(current_fn, &labels::ll_trait_case(i)),
                *fid,
            )
        })
        .collect();
    // Each case is keyed by the implementing class's runtime tag — the same
    // value its allocation stamped, whichever compilation emitted that
    // allocation. `rtti_tag` owns it for exactly that reason: a `TypeId` is an
    // index into the unit that minted it, and the object may have been built
    // by another one.
    let mut cases: Vec<(
        inkwell::values::IntValue<'ctx>,
        inkwell::basic_block::BasicBlock<'ctx>,
    )> = Vec::with_capacity(rows.len());
    for ((class_id, _), (bb, _)) in rows.iter().zip(case_blocks.iter()) {
        let tag = cg.rtti_tag_value(*class_id)?;
        cases.push((cg.ir().const_int_of(i32_ty, u64::from(tag), false), *bb));
    }
    cg.ir().switch(tag, default_bb, &cases)?;

    for (bb, fid) in &case_blocks {
        cg.ir().position(*bb);
        let fn_val = cg.resolve_function(*fid)?;
        let site = cg.ir().call(fn_val, &lowered, labels::LL_CALL)?;
        if let (Some(slot), Some(v)) = (slot, llvm_helpers::call_site_basic(site)) {
            cg.ir().store(slot, v)?;
        }
        cg.ir().br(merge_bb)?;
    }

    // Conformance makes the implementor set exhaustive, so no tag outside
    // it can reach here. Should `trait_dispatch_rows` ever drift from the live
    // class set, abort through the canonical `axle_panic_msg` helper —
    // which prints the diagnostic and aborts — rather than a bare
    // `unreachable` (silent UB: `ud2` at -O0, `undef`-poisoned control
    // flow at -O1+).
    cg.ir().position(default_bb);
    call_builder::emit_panic_msg(
        cg,
        msg::TRAIT_DISPATCH_NO_MATCH_PANIC,
        labels::LL_TRAIT_DISPATCH_ABORT,
    )?;

    cg.ir().position(merge_bb);
    // Any case body may have stashed an exception — poll once on the
    // merged path so an enclosing `try` dispatches and an outer frame
    // eventually catches it. Skipped when no body in the switch can throw:
    // the reachable callees are exactly `rows` (the default arm aborts), and
    // `may_throw` is asked about each of them one by one — the same stamp,
    // read through the same `read::function` surface, that the direct-call
    // path consults for its single callee. Sema takes these very edges in
    // its own fixpoint (`hir_analyses::may_throw`'s `TraitMethod` arm), so
    // the two cannot disagree about which bodies are in the set.
    let any_case_throws = case_blocks.iter().any(|(_, fid)| cg.callee_may_throw(*fid));
    if any_case_throws {
        exceptions::emit_post_call_unwind_check(cg, effect.unwind_cleanups())?;
    }
    match slot {
        Some(slot) => Ok(cg.typed_load(
            Addr::assume(slot, result_llvm),
            result_ty,
            labels::LL_TRAIT_DISPATCH_VAL,
        )?),
        None => Ok(cg.unit_placeholder()),
    }
}

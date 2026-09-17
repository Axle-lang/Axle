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

use axle_hir::{CallEffect, HirExpr, HirType, TypeId};

use axle_codegen_kernel::calls::CallArgs;
use axle_codegen_kernel::downcast;
use axle_codegen_kernel::ir::{Pointer, Value};
use axle_codegen_kernel::regions::{TagSwitch, TagSwitchLabels};

use super::ProgramCodegen;
use crate::error::{internal_err, msg, CodegenError};
use crate::hir_codegen::expr::args;
use crate::hir_codegen::runtime::call_builder;
use crate::hir_codegen::{exceptions, read};
use crate::labels;

/// Lower a trait method call. `args[0]` is the receiver (the object
/// whose `__type_id` selects the body); the remaining args are the
/// user-visible arguments, already in contract order.
///
/// # Errors
/// [`CodegenError`] when the dispatch table and the type checker disagree —
/// no implementor for the trait, a missing or non-pointer receiver, or a case
/// body whose LLVM signature returns void under a non-Unit `result_ty`.
pub(in crate::hir_codegen) fn lower<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    trait_id: TypeId,
    method_index: u32,
    args: &[HirExpr],
    result_ty: &HirType,
    effect: &CallEffect,
) -> Result<Value<'ctx>, CodegenError> {
    let rows = read::class::trait_dispatch_rows(cg, trait_id, method_index)?;
    if rows.is_empty() {
        // Sema accepts a trait call only when at least one concrete
        // class implements it; an empty dispatch table means the
        // `trait_dispatch_rows` analysis and the type checker drifted.
        return Err(internal_err(msg::TRAIT_DISPATCH_NO_IMPLEMENTORS));
    }

    // Lower the call args once (the receiver plus the user args); every
    // case calls the same argument values, only the callee differs.
    let lowered = args::lower_args(cg, args, args::ArgProofs::Stamped(effect))?;
    let recv_ptr = receiver_ptr(&lowered)?;

    let tag = downcast::expect_int(
        cg.ir()
            .load_at(cg.header_tag_ptr(recv_ptr), labels::LL_TRAIT_TAG_LOAD)?,
        "an RTTI tag slot holds an integer",
    )?;

    // The blocks, the per-case branch to the merge and the `switch` are the
    // kernel's; the default arm is this site's, because what a tag outside the
    // implementor set means is a decision only this dispatch can make.
    let mut switch = TagSwitch::open(
        &cg.ir(),
        tag,
        TagSwitchLabels {
            case: labels::LL_TRAIT_CASE,
            cont: labels::LL_TRAIT_DISPATCH_MERGE,
        },
    )?;
    let default_bb = cg.ir().append(labels::LL_TRAIT_DISPATCH_DEFAULT)?;
    let merge_bb = switch.cont();

    // A non-Unit result is funnelled through a slot the cases store into
    // and the merge reads back, sidestepping a phi over the case blocks.
    let result_llvm = cg.mcg.type_mapper.map(result_ty)?;
    let slot = match result_ty {
        HirType::Unit => None,
        _ => Some(cg.entry_slot(result_llvm, labels::LL_TRAIT_DISPATCH_SLOT)?),
    };

    for (class_id, fid) in rows.iter() {
        // Each case is keyed by the implementing class's runtime tag — the
        // same value its allocation stamped, whichever compilation emitted
        // that allocation. `rtti_tag` owns it for exactly that reason: a
        // `TypeId` is an index into the unit that minted it, and the object
        // may have been built by another one.
        switch.arm(&cg.ir(), cg.rtti_tag_const(*class_id)?)?;

        let fn_val = cg.resolve_function(*fid)?;
        let site = cg.ir().call(fn_val, &lowered, labels::LL_CALL)?;
        match (slot, downcast::call_site_basic(site)) {
            (Some(slot), Some(v)) => {
                cg.ir().store_at(slot, v)?;
            }
            // A Unit result funnels through no slot: the merge returns the
            // placeholder and reads nothing back.
            (None, _) => {}
            // The slot exists because `result_ty` is non-Unit, yet this case's
            // body lowers to a void LLVM function. Storing nothing would leave
            // the merge reading an uninitialised alloca — `undef`, silently, on
            // whichever receiver class selects this case. The direct-call path
            // refuses the same shape (`calls::lower_llvm_call`); so does this
            // one, rather than letting the drift reach the binary.
            (Some(_), None) => return Err(internal_err(msg::callee_void_but_non_unit(result_ty))),
        }
    }
    switch.close(&cg.ir(), default_bb)?;

    // Conformance makes the implementor set exhaustive, so no tag outside
    // it can reach here. Should `trait_dispatch_rows` ever drift from the live
    // class set, abort through the canonical `axle_panic_msg` helper —
    // which prints the diagnostic and aborts — rather than a bare
    // `unreachable` (silent UB: `ud2` at -O0, `undef`-poisoned control
    // flow at -O2+).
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
    let any_case_throws = rows.iter().any(|(_, fid)| cg.callee_may_throw(*fid));
    if any_case_throws {
        exceptions::emit_post_call_unwind_check(cg, effect.unwind_cleanups())?;
    }
    match slot {
        Some(slot) => Ok(cg.typed_load(slot, result_ty, labels::LL_TRAIT_DISPATCH_VAL)?),
        None => Ok(cg.unit_placeholder()),
    }
}

/// The object pointer the `__type_id` is read from — argument 0, the receiver
/// sema prepends.
///
/// Two refusals rather than the kernel door's one, because they name different
/// drifts: an absent receiver is sema failing to prepend it, a non-pointer one
/// is an upstream arg wrap having reshaped it. The category is asked rather
/// than assumed because the receiver is the argument a wrap is likeliest to
/// have touched.
///
/// # Errors
/// [`CodegenError`] in both of those cases.
fn receiver_ptr<'ctx>(lowered: &CallArgs<'ctx>) -> Result<Pointer<'ctx>, CodegenError> {
    if lowered.is_empty() {
        return Err(internal_err(msg::TRAIT_DISPATCH_NO_RECEIVER));
    }
    lowered
        .ptr_at(0)
        .map_err(|_| internal_err(msg::TRAIT_DISPATCH_RECEIVER_NOT_PTR))
}

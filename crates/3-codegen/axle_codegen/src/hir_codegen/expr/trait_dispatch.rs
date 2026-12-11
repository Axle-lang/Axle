//! RTTI-backed trait method dispatch.
//!
//! Lowers a `HirCallTarget::TraitMethod { trait_id, method_index }` call. Sema
//! typed the receiver as the trait and resolved the `method_index`-th slot of the
//! trait contract; the concrete body is selected here at runtime by the
//! receiver's `__type_id`.
//!
//! The receiver is a plain object pointer (no fat pointer). A throwable class
//! lays its exception header ahead of the `__type_id`, shifting the tag off
//! offset 0, but sema's E0609 gate (`hir_checks::trait_conformance`) forbids a
//! throwable class from implementing a trait, so every implementer that can flow
//! into a trait-typed slot is a normal class whose tag IS the leading header word
//! (see `rtti_tag`). That word is loaded and `switch`ed on to the concrete
//! `FunctionId` of each implementing class, read from
//! `program.trait_dispatch_rows[(trait, class)][method_index]` (filled by sema's
//! `trait_dispatch_rows` analysis). Conformance refuses a concrete implementer
//! with no body for a contract method, so the switch is exhaustive over the
//! implementors; its default arm aborts through `axle_panic_msg` should the table
//! drift from the live class set, rather than emit `unreachable` UB.

use axle_hir::{HirType, TypeId};

use axle_codegen_llvm_kernel::calls::CallArgs;
use axle_codegen_llvm_kernel::downcast;
use axle_codegen_llvm_kernel::ir::{Pointer, Value};
use axle_codegen_llvm_kernel::regions::{TagSwitch, TagSwitchLabels};

use super::calls::CallOperands;
use super::ProgramCodegen;
use crate::error::{internal_err, msg, CodegenError};
use crate::hir_codegen::expr::args;
use crate::hir_codegen::runtime::call_builder;
use crate::hir_codegen::{exceptions, read};
use crate::labels;

/// Lowers a trait method call. `args[0]` is the receiver, whose `__type_id`
/// selects the body; the rest are the user-visible arguments in contract order.
///
/// # Errors
/// [`CodegenError`] when the dispatch table and the type checker disagree —
/// no implementor for the trait, a missing or non-pointer receiver, or a case
/// body whose LLVM signature returns void under a non-Unit `result_ty`.
pub(in crate::hir_codegen) fn lower<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    trait_id: TypeId,
    method_index: u32,
    operands: CallOperands<'_>,
) -> Result<Value<'ctx>, CodegenError> {
    let CallOperands {
        args,
        result_ty,
        effect,
    } = operands;
    let receiver = args
        .first()
        .map(|arg| &arg.ty)
        .ok_or_else(|| internal_err(msg::TRAIT_DISPATCH_NO_RECEIVER))?;
    let rows = read::class::trait_dispatch_rows(cg, trait_id, method_index, receiver)?;
    if rows.is_empty() {
        // Sema accepts a trait call only with at least one implementor.
        return Err(internal_err(msg::TRAIT_DISPATCH_NO_IMPLEMENTORS));
    }

    // Lowered once: every case calls the same arguments, only the callee differs.
    let lowered = args::lower_args(cg, args, args::ArgProofs::Stamped(effect))?;
    let recv_ptr = receiver_ptr(&lowered)?;

    let tag = downcast::expect_int(
        cg.ir()
            .load_at(cg.header_tag_ptr(recv_ptr), labels::LL_TRAIT_TAG_LOAD)?,
        "an RTTI tag slot holds an integer",
    )?;

    // The kernel owns the blocks, the case branches and the `switch`; the default
    // arm is this site's, since only this dispatch knows what a tag outside the
    // implementor set means.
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

    // A non-Unit result goes through a slot the cases store into and the merge
    // reads back, instead of a φ over the case blocks.
    let result_llvm = cg.mcg.type_mapper.map(result_ty)?;
    let slot = match result_ty {
        HirType::Unit => None,
        _ => Some(cg.entry_slot(result_llvm, labels::LL_TRAIT_DISPATCH_SLOT)?),
    };

    for (class_id, fid) in rows.iter() {
        // Keyed by the implementing class's runtime tag, the value its allocation
        // stamped: a `TypeId` indexes the unit that minted it and the object may
        // come from another.
        switch.arm(&cg.ir(), cg.rtti_tag_const(*class_id)?)?;

        let fn_val = cg.resolve_function(*fid)?;
        let site = cg.ir().call(fn_val, &lowered, labels::LL_CALL)?;
        match (slot, downcast::call_site_basic(site)) {
            (Some(slot), Some(v)) => {
                cg.ir().store_at(slot, v)?;
            }
            (None, _) => {}
            // Non-Unit `result_ty` yet a void case body: storing nothing would
            // leave the merge reading an uninitialised alloca; refused as the
            // direct-call path does (`calls::call_result`).
            (Some(_), None) => return Err(internal_err(msg::callee_void_but_non_unit(result_ty))),
        }
    }
    switch.close(&cg.ir(), default_bb)?;

    // Conformance makes the implementor set exhaustive; should the table drift,
    // `axle_panic_msg` replaces a bare `unreachable` (`ud2` at `-O0`, poisoned
    // control flow above).
    cg.ir().position(default_bb);
    call_builder::emit_panic_msg(
        cg,
        msg::TRAIT_DISPATCH_NO_MATCH_PANIC,
        labels::LL_TRAIT_DISPATCH_ABORT,
    )?;

    cg.ir().position(merge_bb);
    // Any case body may have stashed an exception: polled once on the merged path
    // so an enclosing `try` catches it, and skipped when no callee in `rows`,
    // the reachable set, can throw.
    let any_case_throws = rows.iter().any(|(_, fid)| cg.callee_may_throw(*fid));
    if any_case_throws {
        exceptions::emit_polled_unwind_check(cg, effect.unwind_replay())?;
    }
    match slot {
        Some(slot) => Ok(cg.typed_load(slot, result_ty, labels::LL_TRAIT_DISPATCH_VAL)?),
        None => Ok(cg.unit_placeholder()),
    }
}

/// The object pointer the `__type_id` is read from: argument 0, the receiver
/// sema prepends.
///
/// Two refusals rather than the kernel door's one, because they name different
/// drifts: an absent receiver is sema failing to prepend it, a non-pointer one an
/// upstream arg wrap having reshaped it.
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

//! Releasing a `dyn Trait` value — the run-time twin of a concrete class's
//! destructor-then-free.
//!
//! A trait-typed value is a bare object pointer: the concrete class, and
//! therefore the destructor to run, is known only from the object's leading
//! `__type_id` word. Sema published the trait's implementer closure
//! (`HirProgram::trait_impl_closure`), which is the same tag set the method
//! dispatch switches on, so this pass lowers one `switch` whose every arm runs
//! that class's destructor (when it has one) and then releases the object.
//!
//! # Entry / exit invariants
//!
//! Entry: `trait_id` names a trait with at least one implementer (a `dyn` value
//! cannot exist otherwise), and `ptr` is the object's own allocation — the
//! release here is the sole one. Exit: exactly one arm ran, and control resumes
//! in the merge block. A tag outside the closure aborts through `axle_panic_msg`
//! rather than a bare `unreachable` (`ud2` / poisoned control flow), the same
//! drift answer the method dispatch gives.
//!
//! The default arm cannot be reached from a well-formed program:
//! `read::class::trait_implementers` is the tag set every trait call and every
//! `is` test already reads.

use axle_hir::TypeId;

use axle_codegen_kernel::downcast;
use axle_codegen_kernel::ir::Pointer;
use axle_codegen_kernel::regions::{TagSwitch, TagSwitchLabels};

use crate::error::{internal_err, msg, CodegenError};
use crate::hir_codegen::alloc::array_free::{emit_dtor_then_free, FreeDoor};
use crate::hir_codegen::runtime::call_builder;
use crate::hir_codegen::{read, ProgramCodegen};
use crate::labels;

/// Tear down the trait-typed object at `ptr`: dispatch on its `__type_id`,
/// run the concrete class's destructor when it has one, then release it.
pub(in crate::hir_codegen) fn emit_trait_teardown<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    trait_id: TypeId,
    ptr: Pointer<'ctx>,
) -> Result<(), CodegenError> {
    let implementers = read::class::trait_implementers(cg, trait_id);
    if implementers.is_empty() {
        return Err(internal_err(msg::TRAIT_DROP_NO_IMPLEMENTORS));
    }

    let tag = downcast::expect_int(
        cg.ir()
            .load_at(cg.header_tag_ptr(ptr), labels::LL_TRAIT_DROP_TAG_LOAD)?,
        "an RTTI tag slot holds an integer",
    )?;

    let mut switch = TagSwitch::open(
        &cg.ir(),
        tag,
        TagSwitchLabels {
            case: labels::LL_TRAIT_DROP_CASE,
            cont: labels::LL_TRAIT_DROP_MERGE,
        },
    )?;
    let default_bb = cg.ir().append(labels::LL_TRAIT_DROP_DEFAULT)?;
    let merge_bb = switch.cont();

    for class in implementers {
        // Keyed by the implementing class's runtime tag, the value its
        // allocation stamped. A value box has a class of its own and is freed
        // the same way: its destructor runs when one is registered, then the
        // object is released.
        switch.arm(&cg.ir(), cg.rtti_tag_const(class)?)?;
        emit_dtor_then_free(cg, Some(class), ptr, FreeDoor::Frame)?;
    }
    switch.close(&cg.ir(), default_bb)?;

    cg.ir().position(default_bb);
    call_builder::emit_panic_msg(
        cg,
        msg::TRAIT_DROP_NO_MATCH_PANIC,
        labels::LL_TRAIT_DROP_ABORT,
    )?;

    cg.ir().position(merge_bb);
    Ok(())
}

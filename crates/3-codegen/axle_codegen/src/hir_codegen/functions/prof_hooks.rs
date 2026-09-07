//! The profiler's entry and exit hooks.
//!
//! Pipeline role: called from [`super::emit_body`] at the top of a function's
//! entry block, and from [`crate::hir_codegen::exit`] on the clean-exit chain.
//! Entry: a function about to be lowered. Exit: two calls, or nothing at all.
//!
//! # Emitted before the optimiser, which is the whole point
//!
//! A sampling profiler reads addresses and needs a symbol table to name them.
//! At `-O2` and above most functions have been folded into their callers and
//! have no symbol left, and this compiler emits no DWARF — a release binary is
//! not the place to carry a profiler's needs. So the name is taken where it is
//! still known: here, before a single pass has run. An inlined body carries
//! the calls that were emitted into it, and they still say which function they
//! came from.
//!
//! # The depth token
//!
//! `enter` answers the shadow-stack depth to return to, and `exit` is handed
//! it back. A plain push/pop would be enough if every entry were matched, and
//! it is not: an exception leaves a function through the unwind path, which
//! runs no exit hook. Handing back a depth lets the next enclosing exit repair
//! the stack instead of leaving every later path one frame too deep.
//!
//! # Nothing is emitted without the flag
//!
//! Both functions return immediately when `opts.profile` is off, so an
//! ordinary build carries no call, no declaration, and no cost.

use crate::error::CodegenError;
use crate::hir_codegen::runtime::call_builder::{RuntimeCall, RuntimeReturn};
use crate::hir_codegen::ProgramCodegen;
use crate::labels::{LL_PROF_DEPTH_SLOT, LL_PROF_ENTER, LL_PROF_EXIT};
use axle_codegen_kernel::expect_int;
use axle_common::abi::symbol;
use axle_hir::HirFunction;
use inkwell::values::PointerValue;

/// Emit `__axle_prof_enter(fn_id)` and stash the depth it answers.
///
/// The depth goes in an entry-block alloca rather than being threaded through
/// the emitter: a function has one entry and many exits, and a slot every exit
/// can load from is the shape that does not need each of them to carry it.
pub(in crate::hir_codegen) fn emit_enter<'ctx>(
    cg: &mut ProgramCodegen<'ctx, '_>,
    f: &HirFunction,
) -> Result<Option<PointerValue<'ctx>>, CodegenError> {
    if !cg.opts.profile {
        return Ok(None);
    }
    let i64_ty = cg.context.i64_type();
    let id = cg.ir().const_exact(i64_ty, i128::from(f.id.0))?;
    let depth = RuntimeCall::new(cg, symbol::PROF_ENTER, RuntimeReturn::Basic(i64_ty.into()))
        .arg_int(id)
        .build(LL_PROF_ENTER)?;
    // The slot is written with the depth the call answered, in the entry
    // block, so `mem2reg` can sink it back into a register once the optimiser
    // sees that every exit reads exactly what the entry wrote.
    let Some(value) = depth else {
        return Ok(None);
    };
    let slot = cg.entry_alloca_init(i64_ty.into(), value, LL_PROF_DEPTH_SLOT)?;
    Ok(Some(slot))
}

/// Emit `__axle_prof_exit(depth)` on a clean exit.
///
/// Placed as late as the chain allows — after the cleanups and the arena
/// rewind — because those are the function's cost too, and a hook that ran
/// before them would credit them to the caller.
pub(in crate::hir_codegen) fn emit_exit(
    cg: &mut ProgramCodegen<'_, '_>,
) -> Result<(), CodegenError> {
    if !cg.opts.profile {
        return Ok(());
    }
    let Some(slot) = cg.state.bindings.prof_depth_slot else {
        return Ok(());
    };
    let i64_ty = cg.context.i64_type();
    let loaded = cg.ir().load(i64_ty, slot, LL_PROF_DEPTH_SLOT)?;
    // The slot was written with the `i64` the entry hook answered, so this
    // is an integer by construction — asked fallibly all the same, because a
    // panicking downcast in codegen aborts the compiler instead of reporting
    // (`axle_internal_lint`'s `panicking-downcast`).
    let depth = expect_int(
        loaded,
        "the profiler's depth slot holds the i64 the entry hook returned",
    )?;
    RuntimeCall::new(cg, symbol::PROF_EXIT, RuntimeReturn::Void)
        .arg_int(depth)
        .build(LL_PROF_EXIT)?;
    Ok(())
}

//! The profiler's entry and exit hooks.
//!
//! Pipeline role: called from [`super::emit_body`] at the top of a function's
//! entry block, from [`crate::hir_codegen::exit`] on the clean-exit chain, and
//! from the start of a `try`'s dispatch chain.
//! Entry: a function about to be lowered. Exit: three calls, or nothing at all.
//!
//! # Emitted before the optimiser, which is the whole point
//!
//! A sampling profiler reads addresses and needs a symbol table to name them.
//! At `-O2` and above most functions have been folded into their callers and
//! have no symbol left, and this compiler emits no DWARF — a release binary is
//! not the place to carry a profiler's needs. So the name is taken where it is
//! known: here, before a single pass has run. An inlined body carries the calls
//! emitted into it, and they say which function they came from.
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

use axle_common::abi::symbol;
use axle_common::IntBits;
use axle_hir::HirFunction;

use axle_codegen_llvm_kernel::downcast;
use axle_codegen_llvm_kernel::ir::Addr;

use crate::error::CodegenError;
use crate::hir_codegen::runtime::call_builder::RuntimeCall;
use crate::hir_codegen::ProgramCodegen;
use crate::labels::{LL_PROF_CATCH, LL_PROF_DEPTH_SLOT, LL_PROF_ENTER, LL_PROF_EXIT};

/// Emit `__axle_prof_enter(fn_id)` and stash the depth it answers.
///
/// The depth goes in an entry-block alloca rather than being threaded through
/// the emitter: a function has one entry and many exits, and a slot every exit
/// can load from is the shape that does not need each of them to carry it.
pub(in crate::hir_codegen) fn emit_enter<'ctx>(
    cg: &mut ProgramCodegen<'ctx, '_>,
    f: &HirFunction,
) -> Result<Option<Addr<'ctx>>, CodegenError> {
    if !cg.opts.profile {
        return Ok(None);
    }
    let i64_ty = cg.types().int(IntBits::B64);
    let id = cg.ir().const_exact(i64_ty, i128::from(f.id.0))?;
    let depth = RuntimeCall::new(cg, symbol::PROF_ENTER)
        .arg(id)
        .build(LL_PROF_ENTER)?;
    // Written in the entry block so `mem2reg` can sink it to a register once
    // every exit is seen to read exactly what the entry wrote.
    let Some(value) = depth else {
        return Ok(None);
    };
    let slot = cg.entry_alloca_init(i64_ty.into(), value, LL_PROF_DEPTH_SLOT)?;
    Ok(Some(slot))
}

/// Emit `__axle_prof_exit(depth)` on a clean exit.
///
/// Placed after the cleanups and the arena rewind, which are the function's cost
/// too; earlier, the hook would credit them to the caller.
pub(in crate::hir_codegen) fn emit_exit(
    cg: &mut ProgramCodegen<'_, '_>,
) -> Result<(), CodegenError> {
    emit_with_depth(cg, symbol::PROF_EXIT, LL_PROF_EXIT)
}

/// Emit `__axle_prof_catch(depth)` where a `try`'s dispatch chain begins.
///
/// An exception reaches a handler without any exit hook having run for the
/// callees it left, so their frames are still on the shadow stack; everything
/// the handler and the rest of the function call would be recorded beneath them.
pub(in crate::hir_codegen) fn emit_catch(
    cg: &mut ProgramCodegen<'_, '_>,
) -> Result<(), CodegenError> {
    emit_with_depth(cg, symbol::PROF_CATCH, LL_PROF_CATCH)
}

/// Call the hook `symbol` with the depth this function's entry hook answered.
fn emit_with_depth(
    cg: &mut ProgramCodegen<'_, '_>,
    hook: &str,
    label: &str,
) -> Result<(), CodegenError> {
    if !cg.opts.profile {
        return Ok(());
    }
    let Some(slot) = cg.state.bindings.prof_depth_slot else {
        return Ok(());
    };
    let loaded = cg.ir().load_at(slot, LL_PROF_DEPTH_SLOT)?;
    // An integer by construction (the entry hook's `i64`), downcast fallibly so
    // a mismatch is reported rather than aborting the compiler.
    let depth = downcast::expect_int(
        loaded,
        "the profiler's depth slot holds the i64 the entry hook returned",
    )?;
    RuntimeCall::new(cg, hook).arg(depth).build(label)?;
    Ok(())
}

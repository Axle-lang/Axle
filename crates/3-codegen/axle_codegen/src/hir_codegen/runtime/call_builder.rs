//! Thin builder around `ProgramCodegen::declare_runtime_fn` +
//! `build_call` that factors out the "lookup-or-declare runtime fn,
//! then invoke it" pattern shared by `misc::{refcount_inc,
//! refcount_dec, lower_free, lower_throw, lower_synchronized}`.
//!
//! ## Argument shapes
//!
//! The typed shortcuts cover only the runtime ABI shapes that
//! exist today —
//!
//! - [`Self::arg_ptr`] — pointer arg (the common case: refcount,
//!   free, throw, etc.).
//! - [`Self::arg_int`] — integer arg (size_t for runtime allocators).
//!
//! No `arg_float` or `arg_struct` (by-value) helper because no
//! runtime primitive currently takes those — adding them would
//! invite call sites to invent shapes that the runtime doesn't
//! implement. If a future runtime symbol does, extend this builder
//! rather than working around it via `declare_runtime_fn` ad-hoc.
//! [`Self::arg`] is the escape hatch for unusual signatures.

use super::ProgramCodegen;
use crate::error::{internal_err, msg, CodegenError};
use crate::hir_codegen::alloc::arena_inline;
use crate::hir_codegen::ctx::llvm_helpers;
use inkwell::types::{BasicMetadataTypeEnum, BasicType, BasicTypeEnum};
use inkwell::values::{BasicMetadataValueEnum, BasicValueEnum, FunctionValue};
use inkwell::AddressSpace;

/// Return-type shape of the runtime primitive being declared.
#[derive(Clone, Copy)]
pub(crate) enum RuntimeReturn<'ctx> {
    /// `void` — no basic value is produced.
    Void,
    /// A non-void basic type — the callee's return value is
    /// propagated to the caller.
    Basic(BasicTypeEnum<'ctx>),
}

/// Fluent builder — see module docs. Construct via
/// [`RuntimeCall::new`], then call `.arg(...)` for each argument and
/// finally `.build(label)` to emit the call.
pub(crate) struct RuntimeCall<'cg, 'ctx, 'hir> {
    cg: &'cg mut ProgramCodegen<'ctx, 'hir>,
    symbol: &'cg str,
    ret: RuntimeReturn<'ctx>,
    arg_vals: Vec<BasicMetadataValueEnum<'ctx>>,
    arg_tys: Vec<BasicMetadataTypeEnum<'ctx>>,
}

impl<'cg, 'ctx, 'hir> RuntimeCall<'cg, 'ctx, 'hir> {
    pub(in crate::hir_codegen) fn new(
        cg: &'cg mut ProgramCodegen<'ctx, 'hir>,
        symbol: &'cg str,
        ret: RuntimeReturn<'ctx>,
    ) -> Self {
        Self {
            cg,
            symbol,
            ret,
            arg_vals: Vec::new(),
            arg_tys: Vec::new(),
        }
    }

    /// Add a generic `(value, type)` argument. Most runtime calls use
    /// [`Self::arg_ptr`] instead.
    pub(in crate::hir_codegen) fn arg(
        mut self,
        value: BasicMetadataValueEnum<'ctx>,
        ty: BasicMetadataTypeEnum<'ctx>,
    ) -> Self {
        self.arg_vals.push(value);
        self.arg_tys.push(ty);
        self
    }

    /// Shortcut for a single pointer argument — the common case.
    pub(in crate::hir_codegen) fn arg_ptr(self, ptr: inkwell::values::PointerValue<'ctx>) -> Self {
        let ptr_ty = self.cg.context.ptr_type(AddressSpace::default());
        self.arg(
            BasicMetadataValueEnum::PointerValue(ptr),
            BasicMetadataTypeEnum::PointerType(ptr_ty),
        )
    }

    /// Shortcut for a single integer argument. Used by runtime
    /// allocators (`sizeof(T)` is an `i64`).
    ///
    /// The declared argument width is taken from the *value* passed in,
    /// not from the runtime symbol's canonical C signature. Every runtime
    /// primitive that takes an integer takes a `size_t` (allocator byte
    /// sizes), an arena mark, or an array index / length — all `i64` on
    /// the 64-bit target ABI. `declare_runtime_fn`'s signature-conflict
    /// guard only catches a width drift once a *second* site redeclares
    /// the same symbol with a different width; the first site to declare a
    /// symbol silently pins whatever width it hands over. The debug guard
    /// below pins the canonical width so a narrow value (a missing
    /// `sext`/`zext`) fails loudly in debug instead of declaring the
    /// symbol at the wrong width and corrupting an allocation size.
    pub(in crate::hir_codegen) fn arg_int(self, v: inkwell::values::IntValue<'ctx>) -> Self {
        // A future runtime symbol that genuinely takes a narrower integer
        // should extend this helper (add a widthed shortcut) rather than
        // route a non-i64 value through the size_t path.
        debug_assert!(
            v.get_type() == self.cg.context.i64_type(),
            "RuntimeCall::arg_int: runtime integer arguments are i64 (size_t / \
             index / length) on the target ABI; got a {}-bit value — the call \
             site must widen it before handing it to a runtime primitive",
            v.get_type().get_bit_width()
        );
        let ty = v.get_type();
        self.arg(
            BasicMetadataValueEnum::IntValue(v),
            BasicMetadataTypeEnum::IntType(ty),
        )
    }

    /// Idempotently declare the function and emit the call.
    /// Returns `Some(value)` when the callee has a non-void return
    /// and LLVM produced a basic value for it; `None` for void.
    ///
    /// Callers that declared `RuntimeReturn::Basic(_)` should reach
    /// for [`Self::build_basic`] instead — it folds the `.ok_or_else`
    /// boilerplate (and embeds the symbol name in the diagnostic).
    pub(in crate::hir_codegen) fn build(
        self,
        label: &str,
    ) -> Result<Option<BasicValueEnum<'ctx>>, CodegenError> {
        let Self {
            cg,
            symbol,
            ret,
            arg_vals,
            arg_tys,
        } = self;
        let fn_ty = match ret {
            RuntimeReturn::Void => cg.context.void_type().fn_type(&arg_tys, false),
            RuntimeReturn::Basic(b) => b.fn_type(&arg_tys, false),
        };
        let fn_val: FunctionValue<'ctx> = cg.declare_runtime_fn(symbol, fn_ty)?;
        // A runtime call may run a user callback (comparator, spawn thunk) that
        // allocates arena and marks `@axle_arena_cursor`; flush the local bump
        // slot to the global first. No-op outside an arena scope.
        arena_inline::sync_arena_cursor(cg)?;
        let site = cg.ir().call(fn_val, &arg_vals, label)?;
        // The callee may have allocated, swapping the active chunk, and may have
        // rewound to its own mark — either way the runtime wrote `chunk_base` /
        // `chunk_end`, so this frame's cached pair is stale. No-op outside an
        // arena scope.
        arena_inline::refill_chunk_slots(cg)?;
        // The callee is opaque to this frame: it may write through a pointer it
        // was handed, and a stdlib native may `realloc` the buffer behind one —
        // which is the exact hazard `clear_all_fn_scope_caches` was written
        // for, and it was reached only from the *user*-call path. 38 runtime
        // calls went through here invalidating nothing, so a load cached before
        // one could answer from memory the callee had already moved.
        //
        // Invalidating here rather than at each site is the point: this is the
        // one place a runtime call is emitted, so no future one can forget.
        cg.clear_local_load_cache();
        Ok(llvm_helpers::call_site_basic(site))
    }

    /// Emit the call and assert it produced a basic value. Convenience
    /// over [`Self::build`] for the typed-return path — callers that
    /// declared `RuntimeReturn::Basic(_)` always expect a value, so the
    /// `Result<Option<…>>` shape forces them into the same
    /// `.ok_or_else(internal_err(...))` boilerplate. Centralise it
    /// here, embedding the runtime symbol name in the diagnostic so
    /// the per-call-site error constant goes away.
    pub(in crate::hir_codegen) fn build_basic(
        self,
        label: &str,
    ) -> Result<BasicValueEnum<'ctx>, CodegenError> {
        let symbol = self.symbol.to_string();
        self.build(label)?
            .ok_or_else(|| internal_err(msg::runtime_basic_call_returned_void(&symbol)))
    }
}

/// Emit `axle_panic_msg(msg_ptr); unreachable;` at the current
/// builder position. The message is interned as a private
/// `\0`-terminated module global (deduped against
/// `cstring_cache`, so a panic site reusing the same text
/// reaches the same global), and the call uses the same shared
/// `RuntimeCall` machinery as everything else in this module.
///
/// Used by codegen-synthesised guards (array-size, signed-div
/// overflow, …) where the error is **not** a user-throwable
/// exception — calling `axle_unhandled_exception` from those
/// sites produced the misleading "exception at 0x0" stderr line
/// because no exception was ever in flight.
impl<'ctx> ProgramCodegen<'ctx, '_> {
    /// The pointer to `msg`'s NUL-terminated global, minting it once per
    /// distinct message.
    ///
    /// Shared because two emitters hand a message to the same abort: the guard
    /// blocks below, and the allocation refusal check the kernel emits. Two
    /// globals for one string is a byte-for-byte duplicate in every binary that
    /// allocates.
    pub(in crate::hir_codegen) fn panic_message_ptr(
        &mut self,
        msg: &str,
    ) -> Result<inkwell::values::PointerValue<'ctx>, CodegenError> {
        if let Some(cached) = self.mcg.cstring_cache.get(msg).copied() {
            return Ok(cached);
        }
        let global = self
            .ir()
            .global_string_ptr(msg, crate::labels::LL_PANIC_MSG_CSTR)?;
        let p = global.as_pointer_value();
        self.mcg.cstring_cache.insert(msg.to_string(), p);
        Ok(p)
    }
}

pub(in crate::hir_codegen) fn emit_panic_msg<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    msg: &str,
    label: &str,
) -> Result<(), CodegenError> {
    use axle_common::abi::symbol;

    let msg_ptr = cg.panic_message_ptr(msg)?;

    RuntimeCall::new(cg, symbol::PANIC_MSG, RuntimeReturn::Void)
        .arg_ptr(msg_ptr)
        .build(label)?;
    cg.ir().unreachable()?;
    Ok(())
}

/// Emit a runtime guard:
///
/// ```text
/// if bad { axle_panic_msg(panic_msg); unreachable; }
/// // builder positioned at the ok continuation
/// ```
///
/// Single entry point for the open-coded `panic_bb + ok_bb +
/// cond_branch + emit_panic_msg + position_at_end` pattern. Every
/// runtime guard (array-size, signed div-by-zero, future overflow /
/// null-deref / bounds-check guards) routes through here so the
/// branch-weight profile and panic-bb shape stay consistent.
///
/// `bad` is the i1 condition — `true` means panic. The caller
/// builds it (typically a single `build_int_compare`); the helper
/// owns everything else.
pub(in crate::hir_codegen) fn emit_runtime_guard<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    bad: inkwell::values::IntValue<'ctx>,
    panic_bb_label: &str,
    ok_bb_label: &str,
    abort_label: &str,
    panic_msg: &str,
) -> Result<(), CodegenError> {
    emit_guard_with(cg, bad, panic_bb_label, ok_bb_label, |cg| {
        emit_panic_msg(cg, panic_msg, abort_label)
    })
}

/// Like [`emit_runtime_guard`] but the panic block calls
/// `axle_panic_oob(index, len)` so the array-bounds trap names the
/// offending values. Used by the `arr[i]` guard.
pub(in crate::hir_codegen) fn emit_oob_guard<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    bad: inkwell::values::IntValue<'ctx>,
    index: inkwell::values::IntValue<'ctx>,
    len: inkwell::values::IntValue<'ctx>,
    panic_bb_label: &str,
    ok_bb_label: &str,
    call_label: &str,
) -> Result<(), CodegenError> {
    emit_guard_with(cg, bad, panic_bb_label, ok_bb_label, |cg| {
        RuntimeCall::new(cg, axle_common::abi::symbol::PANIC_OOB, RuntimeReturn::Void)
            .arg_int(index)
            .arg_int(len)
            .build(call_label)?;
        cg.ir().unreachable()?;
        Ok(())
    })
}

/// Shared skeleton for a runtime guard: `if bad { <fill_panic>;
/// unreachable }`, with the builder left on the ok continuation.
/// `fill_panic` emits the abort body (a panic-msg call or a typed panic call)
/// and the terminating `unreachable`. Centralises the `RuntimeErrorGuard`
/// branch-weight profile so every guard site (array-size, signed
/// div-by-zero, array-bounds, …) stays consistent.
///
/// **No `@llvm.assume(!bad)` is emitted here.** The panic arm ends in
/// `unreachable`, so the branch itself already states that `bad` is false in
/// every block the ok arm dominates — an assume restating it is a value, an
/// `xor` and a call carrying no information LLVM did not have from the
/// terminator. An assume belongs where a check was *elided* and the fact has
/// no other carrier (`expr::args::assume_nonneg_if_stamped`), not where the
/// check was taken.
fn emit_guard_with<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    bad: inkwell::values::IntValue<'ctx>,
    panic_bb_label: &str,
    ok_bb_label: &str,
    fill_panic: impl FnOnce(&mut ProgramCodegen<'ctx, 'hir>) -> Result<(), CodegenError>,
) -> Result<(), CodegenError> {
    use crate::hir_codegen::optimization::branch_weights::{self, BranchProfile};

    // A condition that is constantly false guards nothing: emitting it costs two
    // basic blocks, a branch, a panic call and an `unreachable` for a path no
    // execution takes, and it splits the block a caller was mid-way through for
    // no reason. The caller simply continues where it stood.
    //
    // Only the provably-false constant is folded. A constantly *true* condition
    // is left alone on purpose: it means the caller has computed a guard that
    // always trips, which is a bug in the caller worth seeing in the IR rather
    // than a shape to optimise.
    if matches!(bad.get_zero_extended_constant(), Some(0)) {
        return Ok(());
    }

    let function = cg.current_function()?;
    let panic_bb = cg.ir().append_in(function, panic_bb_label);
    let ok_bb = cg.ir().append_in(function, ok_bb_label);
    let br = cg.ir().cond_br(bad, panic_bb, ok_bb)?;
    // The `RuntimeErrorGuard` profile (`(1, 1000)`) was authored for
    // this site (see `branch_weights::BranchProfile` doc). Without it,
    // LLVM's CFG layout treats the unwind-and-abort branch as equally
    // likely and leaves the panic block inline with the hot path —
    // poisoning branch prediction and stretching the I-cache window
    // around every divisor / array-size / bounds check.
    branch_weights::attach(cg.context, br, BranchProfile::RuntimeErrorGuard)?;
    cg.ir().position(panic_bb);
    fill_panic(cg)?;
    // The panic arm ends in `unreachable`, so the branch itself already
    // states that `bad` is false in every block `ok_bb` dominates — that is
    // what carries the invariant downstream (a `count <= 0` guard leaves
    // every later `count` use known-positive), and it needs no restating.
    cg.ir().position(ok_bb);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use axle_hir::stdlib_metadata::StdlibMetadata;
    use axle_hir::HirProgram;
    use inkwell::context::Context;

    /// Build a bare `ProgramCodegen` over an empty `HirProgram` and
    /// position its builder inside a fresh host function so runtime
    /// calls have a valid insertion point.
    fn fresh_in_function<'ctx, 'hir>(
        context: &'ctx Context,
        hir: &'hir HirProgram,
    ) -> ProgramCodegen<'ctx, 'hir> {
        let cg = ProgramCodegen::new_with_opts(
            context,
            "call_builder_test",
            StdlibMetadata::empty(),
            hir,
            crate::hir_codegen::CodegenOptions::default(),
        )
        .expect("ProgramCodegen::new_with_opts must succeed for an empty HIR program");
        let host_ty = cg.context.void_type().fn_type(&[], false);
        let host = cg
            .mcg
            .module
            .add_function("call_builder_host", host_ty, None);
        let entry = cg.ir().append_in(host, "entry");
        cg.ir().position(entry);
        cg
    }

    /// `build_basic` on a `Void` callee must return `Err` — the
    /// declared `RuntimeReturn::Basic(_)` / actual-void mismatch is
    /// the sema↔codegen drift the diagnostic exists to surface, not a
    /// `None` to be silently swallowed.
    #[test]
    fn test_build_basic_on_void_callee_is_err() {
        let context = Context::create();
        let hir = HirProgram::default();
        let mut cg = fresh_in_function(&context, &hir);

        let result = RuntimeCall::new(&mut cg, "axle_void_probe", RuntimeReturn::Void)
            .build_basic(crate::labels::LL_NOOP);

        assert!(
            matches!(result, Err(CodegenError::Internal { .. })),
            "build_basic on a void callee must be an internal error, got {result:?}"
        );
    }

    /// `emit_panic_msg` interns the message string once: two calls with
    /// the same text resolve to a single deduplicated module global
    /// (via `cstring_cache`), so the module carries exactly one private
    /// constant for that text rather than two.
    #[test]
    fn test_emit_panic_msg_dedups_identical_text() {
        let context = Context::create();
        let hir = HirProgram::default();
        let mut cg = fresh_in_function(&context, &hir);

        emit_panic_msg(&mut cg, "boom", crate::labels::LL_NOOP).expect("first panic emit");
        // After the first `unreachable`, re-position the builder in a
        // fresh block so the second emit has a live insertion point.
        let host = cg.current_function().expect("host function");
        let second = cg.ir().append_in(host, "second");
        cg.ir().position(second);
        emit_panic_msg(&mut cg, "boom", crate::labels::LL_NOOP).expect("second panic emit");

        assert_eq!(
            cg.mcg.cstring_cache.len(),
            1,
            "identical panic text must dedup to one interned global"
        );
    }
}

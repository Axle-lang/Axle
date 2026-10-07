//! Declaring a runtime primitive and calling it, as one step.
//!
//! [`RuntimeCall::new`] names a catalogued symbol and reads its shape from
//! `abi::runtime_fn`. The call site supplies values and nothing else: the
//! return type and the parameter widths both come from the row the runtime's
//! own `extern "C"` is written against, so a site cannot state a signature the
//! callee does not have — the linker resolves the symbol either way, nothing
//! faults at the boundary, and the callee reads a frame the caller never built.
//!
//! [`RuntimeCall::shaped`] is the door for the rest — a symbol computed at the
//! site, or one answering a shape `ReturnTy` cannot spell. There the caller
//! names what comes back, from the two shapes that arise: a handle, or the
//! register pair a magic-division constant is returned in. It never answers
//! `void`, because a `void` return is one the table can hold and a symbol that
//! has one wants a row.
//!
//! [`Self::arg`] adds one argument, whatever its shape.

use axle_common::abi::symbol;

use axle_codegen_kernel::bounds::SplitLabels;
use axle_codegen_kernel::calls::{ArgMismatch, CallArgs, ShapedReturn};
use axle_codegen_kernel::downcast;
use axle_codegen_kernel::ir::{Cond, Function, Value};

use super::ProgramCodegen;
use crate::error::{internal_err, msg, CodegenError};
use crate::hir_codegen::alloc::arena_inline;
use crate::hir_codegen::expr::leaves::string_literal::CStringPtr;
use crate::hir_codegen::optimization::branch_weights::{self, BranchProfile};
use crate::hir_codegen::optimization::runtime_attrs;
use crate::labels;

/// Fluent builder — see the module doc. Construct via [`RuntimeCall::new`] or
/// [`RuntimeCall::shaped`], add each argument, then `.build(label)`.
pub(in crate::hir_codegen) struct RuntimeCall<'cg, 'ctx, 'hir> {
    cg: &'cg mut ProgramCodegen<'ctx, 'hir>,
    symbol: &'cg str,
    /// What a [`RuntimeCall::shaped`] caller says comes back; `None` when the
    /// catalogue supplies the whole signature.
    ret: Option<ShapedReturn>,
    args: CallArgs<'ctx>,
}

impl<'cg, 'ctx, 'hir> RuntimeCall<'cg, 'ctx, 'hir> {
    /// A call to a catalogued symbol — the row supplies the signature.
    pub(in crate::hir_codegen) fn new(
        cg: &'cg mut ProgramCodegen<'ctx, 'hir>,
        symbol: &'cg str,
    ) -> Self {
        Self {
            cg,
            symbol,
            ret: None,
            args: CallArgs::new(),
        }
    }

    /// A call whose return type the caller states, for a symbol no row can
    /// describe — see the module doc.
    pub(in crate::hir_codegen) fn shaped(
        cg: &'cg mut ProgramCodegen<'ctx, 'hir>,
        symbol: &'cg str,
        ret: ShapedReturn,
    ) -> Self {
        Self {
            cg,
            symbol,
            ret: Some(ret),
            args: CallArgs::new(),
        }
    }

    /// Add one argument, in call order.
    ///
    /// It takes the value and nothing else: the parameter type the declaration
    /// needs comes from the value itself, so there is no second list to state
    /// it in and nothing for it to disagree with. A pointer, an integer and a
    /// struct returned by value all go through this one door.
    pub(in crate::hir_codegen) fn arg(mut self, value: impl Into<Value<'ctx>>) -> Self {
        self.args.push(value);
        self
    }

    /// Declare the function and emit the call.
    /// Returns `Some(value)` when the callee has a non-void return
    /// and LLVM produced a basic value for it; `None` for void.
    ///
    /// Callers built through [`Self::shaped`] should reach for
    /// [`Self::build_basic`] instead — it folds the `.ok_or_else` boilerplate
    /// and embeds the symbol name in the diagnostic.
    ///
    /// # Errors
    /// For a catalogued symbol, `msg::runtime_arg_count_off_catalogue` or
    /// `msg::runtime_arg_type_off_catalogue` when the values do not match the
    /// row — a wrong count, or a width the row does not declare.
    pub(in crate::hir_codegen) fn build(
        self,
        label: &str,
    ) -> Result<Option<Value<'ctx>>, CodegenError> {
        let Self {
            cg,
            symbol,
            ret,
            args,
        } = self;
        let fn_val: Function<'ctx> = match ret {
            Some(shape) => {
                let fn_ty = args.shaped_fn_type(cg.types(), shape)?;
                cg.declare_shaped_fn(symbol, fn_ty)?
            }
            None => {
                let f = cg.declare_runtime(symbol)?;
                check_args_against(symbol, f, &args)?;
                f
            }
        };
        // A callee may run user code that marks the arena, or swap its chunk:
        // flush the bump slot before, reload the chunk slots after — unless its
        // row writes nothing (the exception poll), which can do neither.
        let may_move_arena = !runtime_attrs::writes_nothing(symbol);
        if may_move_arena {
            arena_inline::sync_arena_cursor(cg)?;
        }
        let site = cg.ir().call(fn_val, &args, label)?;
        if may_move_arena {
            arena_inline::refill_chunk_slots(cg)?;
        }
        // The callee is opaque to this frame: it may write through a pointer it
        // was handed, and a stdlib native may `realloc` the buffer behind one.
        // A load cached before the call would otherwise answer from memory the
        // callee has already moved.
        //
        // Invalidating here rather than at each site is the point: this is the
        // one place a runtime call is emitted, so no future one can forget.
        cg.clear_local_load_cache();
        Ok(downcast::call_site_basic(site))
    }

    /// Emit the call and assert it produced a basic value. Convenience over
    /// [`Self::build`] for the typed-return path — a caller that expects a
    /// value would otherwise repeat the same `.ok_or_else(internal_err(…))`
    /// at every site. The symbol name goes into the diagnostic here, so no
    /// site needs its own error constant.
    pub(in crate::hir_codegen) fn build_basic(
        self,
        label: &str,
    ) -> Result<Value<'ctx>, CodegenError> {
        let symbol = self.symbol.to_string();
        self.build(label)?
            .ok_or_else(|| internal_err(msg::runtime_basic_call_returned_void(&symbol)))
    }
}

/// Refuse arguments that are not what the declared function takes.
///
/// The comparison is possible only because the declaration comes from the
/// catalogue rather than from the arguments: a signature assembled out of the
/// values agrees with any set of them, so the values have nothing to be wrong
/// against. Against the row they do — a count the callee does not take, or a
/// width it does not read.
fn check_args_against<'ctx>(
    symbol: &str,
    f: Function<'ctx>,
    args: &CallArgs<'ctx>,
) -> Result<(), CodegenError> {
    match args.mismatch_against(f)? {
        None => Ok(()),
        Some(ArgMismatch::Count { declared, given }) => Err(internal_err(
            msg::runtime_arg_count_off_catalogue(symbol, declared, given),
        )),
        Some(ArgMismatch::Type {
            index,
            declared,
            given,
        }) => Err(internal_err(msg::runtime_arg_type_off_catalogue(
            symbol, index, declared, given,
        ))),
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
    ) -> Result<CStringPtr<'ctx>, CodegenError> {
        if let Some(cached) = self.mcg.cstring_cache.get(msg).copied() {
            return Ok(cached);
        }
        let global = self
            .ir()
            .global_string_ptr(msg, labels::LL_PANIC_MSG_CSTR)?;
        let p = CStringPtr::new(global.address());
        self.mcg.cstring_cache.insert(msg.to_string(), p);
        Ok(p)
    }
}

pub(in crate::hir_codegen) fn emit_panic_msg<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    msg: &str,
    label: &str,
) -> Result<(), CodegenError> {
    let msg_ptr = cg.panic_message_ptr(msg)?;

    RuntimeCall::new(cg, symbol::PANIC_MSG)
        .arg(msg_ptr.as_c_arg())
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
    bad: Cond<'ctx>,
    panic_bb_label: &str,
    ok_bb_label: &str,
    abort_label: &str,
    panic_msg: &str,
) -> Result<(), CodegenError> {
    emit_guard_with(cg, bad, panic_bb_label, ok_bb_label, |cg| {
        emit_panic_msg(cg, panic_msg, abort_label)
    })
}

/// Shared skeleton for a runtime guard: `if bad { <fill_panic>;
/// unreachable }`, with the builder left on the ok continuation.
/// `fill_panic` emits the abort body (a panic-msg call or a typed panic call)
/// and the terminating `unreachable`. Centralises the `RuntimeErrorGuard`
/// branch-weight profile so every guard site (array-size, signed
/// div-by-zero, …) stays consistent.
///
/// **No `@llvm.assume(!bad)` is emitted here.** The panic arm ends in
/// `unreachable`, so the branch itself already states that `bad` is false in
/// every block the ok arm dominates — an assume restating it is a value, an
/// `xor` and a call carrying no information LLVM did not have from the
/// terminator. An assume belongs where a check was *elided* and the fact has
/// no other carrier (`expr::args`), not where the
/// check was taken.
fn emit_guard_with<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    bad: Cond<'ctx>,
    panic_bb_label: &str,
    ok_bb_label: &str,
    fill_panic: impl FnOnce(&mut ProgramCodegen<'ctx, 'hir>) -> Result<(), CodegenError>,
) -> Result<(), CodegenError> {
    // The blocks, the branch and the fold of a compare that cannot be true are
    // the kernel's guard skeleton — the same one `guard_index` and the
    // narrowing window ride. A `None` is that fold: nothing was emitted and
    // the builder stands where it did, so the caller simply continues.
    let labels = SplitLabels {
        abort_block: panic_bb_label,
        ok_block: ok_bb_label,
    };
    let Some(split) = cg.ir().guard_split(bad, &labels)? else {
        return Ok(());
    };
    // The builder stands in the panic block: the abort body is the caller's,
    // and the kernel's receipt is what moves on to the ok path afterwards.
    fill_panic(cg)?;
    // The panic arm ends in `unreachable`, so the branch itself already
    // states that `bad` is false in every block the ok block dominates — that
    // is what carries the invariant downstream (a `count <= 0` guard leaves
    // every later `count` use known-positive), and it needs no restating.
    let br = cg.ir().resume_after_guard(split);
    // The `RuntimeErrorGuard` profile (see `branch_weights::BranchProfile`) was
    // authored for this site: without it LLVM treats the unwind-and-abort branch
    // as equally likely, leaving the panic block inline with the hot path and
    // stretching the I-cache window around every bounds / divisor check.
    branch_weights::attach(cg.md(), br, BranchProfile::RuntimeErrorGuard)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use axle_common::IntBits;
    use axle_hir::stdlib_metadata::StdlibMetadata;
    use axle_hir::HirProgram;

    use axle_codegen_kernel::calls::FnParams;
    use axle_codegen_kernel::ir::Context;

    use super::*;
    use crate::hir_codegen::CodegenOptions;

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
            CodegenOptions::default(),
        )
        .expect("ProgramCodegen::new_with_opts must succeed for an empty HIR program");
        let host_ty = FnParams::new().fn_type_void(context.types());
        let host = cg
            .mcg
            .module
            .declare_function("call_builder_host", host_ty, None);
        let entry = cg.ir().append_in(host, "entry");
        cg.ir().position(entry);
        cg
    }

    /// `build_basic` on a callee the row declares `void` must return `Err`: a
    /// caller asking for a value from a symbol that answers none is a
    /// sema↔codegen drift, not a `None` to swallow.
    #[test]
    fn test_build_basic_on_void_callee_is_err() {
        let context = Context::new();
        let hir = HirProgram::default();
        let mut cg = fresh_in_function(&context, &hir);
        let ptr = cg.pointer_type().const_null();

        let result = RuntimeCall::new(&mut cg, symbol::FREE)
            .arg(ptr)
            .build_basic(labels::LL_NOOP);

        assert!(
            matches!(result, Err(CodegenError::Internal { .. })),
            "build_basic on a void callee must be an internal error, got {result:?}"
        );
    }

    /// How many instructions of `ir` store to, and load from, the arena global
    /// `name` — `(stores, loads)`.
    fn arena_global_traffic(ir: &str, name: &str) -> (usize, usize) {
        let global = format!("@{name}");
        let naming = || ir.lines().filter(|line| line.contains(&global));
        let stores = naming()
            .filter(|line| line.trim_start().starts_with("store "))
            .count();
        let loads = naming().filter(|line| line.contains("= load ")).count();
        (stores, loads)
    }

    /// A runtime call whose row writes nothing — the exception poll — can
    /// neither mark nor swap the arena, so the door neither flushes the cursor
    /// before it nor reloads the chunk after it. A row that may (`axle_coro_await`,
    /// which parks) still gets both: the contrast that shows the skip is the
    /// row's verdict and not a lost sync.
    #[test]
    fn test_runtime_call_skips_the_arena_sync_around_a_row_that_writes_nothing() {
        let context = Context::new();
        let hir = HirProgram::default();
        let mut cg = fresh_in_function(&context, &hir);
        arena_inline::emit_arena_mark(&mut cg).expect("the arena mark must lower");
        let ir = cg.mcg.module.ir_text();
        let before_cursor = arena_global_traffic(&ir, symbol::ARENA_CURSOR);
        let before_base = arena_global_traffic(&ir, symbol::ARENA_CHUNK_BASE);

        RuntimeCall::new(&mut cg, symbol::HAS_EXCEPTION)
            .build_basic(labels::LL_NOOP)
            .expect("the exception poll must lower");
        let ir = cg.mcg.module.ir_text();
        assert_eq!(
            arena_global_traffic(&ir, symbol::ARENA_CURSOR),
            before_cursor,
            "the poll writes nothing, so the cursor is not flushed before it:\n{ir}"
        );
        assert_eq!(
            arena_global_traffic(&ir, symbol::ARENA_CHUNK_BASE),
            before_base,
            "the poll swaps no chunk, so the chunk slots are not reloaded:\n{ir}"
        );

        let handle = cg.types().int(IntBits::B64).const_zero();
        RuntimeCall::new(&mut cg, symbol::CORO_AWAIT)
            .arg(handle)
            .build_basic(labels::LL_NOOP)
            .expect("the await must lower");
        let ir = cg.mcg.module.ir_text();
        assert_eq!(
            arena_global_traffic(&ir, symbol::ARENA_CURSOR).0,
            before_cursor.0 + 1,
            "a parking call flushes the cursor first:\n{ir}"
        );
        assert_eq!(
            arena_global_traffic(&ir, symbol::ARENA_CHUNK_BASE).1,
            before_base.1 + 1,
            "a parking call reloads the chunk base after:\n{ir}"
        );
    }

    /// `emit_panic_msg` interns the message string once: two calls with
    /// the same text resolve to a single deduplicated module global
    /// (via `cstring_cache`), so the module carries exactly one private
    /// constant for that text rather than two.
    #[test]
    fn test_emit_panic_msg_dedups_identical_text() {
        let context = Context::new();
        let hir = HirProgram::default();
        let mut cg = fresh_in_function(&context, &hir);

        emit_panic_msg(&mut cg, "boom", labels::LL_NOOP).expect("first panic emit");
        // After the first `unreachable`, re-position the builder in a
        // fresh block so the second emit has a live insertion point.
        let host = cg.current_function().expect("host function");
        let second = cg.ir().append_in(host, "second");
        cg.ir().position(second);
        emit_panic_msg(&mut cg, "boom", labels::LL_NOOP).expect("second panic emit");

        assert_eq!(
            cg.mcg.cstring_cache.len(),
            1,
            "identical panic text must dedup to one interned global"
        );
    }
}

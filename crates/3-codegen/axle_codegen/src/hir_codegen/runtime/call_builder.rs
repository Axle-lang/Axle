//! Declaring a runtime primitive and calling it, as one step.
//!
//! [`RuntimeCall::new`] names a catalogued symbol and reads its shape from
//! `abi::runtime_fn`.
//!
//! The call site supplies values and nothing else: the return type and the
//! parameter widths both come from the row the runtime's own `extern "C"` is
//! written against, so a site cannot state a signature the callee does not have
//! — the linker resolves the symbol either way, nothing faults at the boundary,
//! and the callee reads a frame the caller never built.
//!
//! [`RuntimeCall::shaped`] is the door for the rest — a symbol computed at the
//! site, or one answering a shape `ReturnTy` cannot spell.
//!
//! There the caller names what comes back, from the two shapes that arise: a
//! handle, or the register pair a magic-division constant is returned in. It
//! never answers `void`, because a `void` return is one the table can hold and
//! a symbol that has one wants a row.
//!
//! [`RuntimeCall::arg`] adds one argument, whatever its shape.
//!
//! The panic-message and guard emitters below serve the codegen-synthesised
//! checks that abort through `axle_panic_msg` rather than throw.

use axle_common::abi::symbol;

use axle_codegen_llvm_kernel::bounds::SplitLabels;
use axle_codegen_llvm_kernel::calls::{ArgMismatch, CallArgs, ShapedReturn};
use axle_codegen_llvm_kernel::downcast;
use axle_codegen_llvm_kernel::ir::{Cond, Function, Value};

use crate::error::{internal_err, msg, CodegenError};
use crate::hir_codegen::alloc::arena_inline;
use crate::hir_codegen::expr::leaves::string_literal::CStringPtr;
use crate::hir_codegen::optimization::branch_weights::{self, BranchProfile};
use crate::hir_codegen::optimization::runtime_attrs;
use crate::hir_codegen::ProgramCodegen;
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

    /// Add one argument, in call order. The parameter type the declaration
    /// needs comes from the value itself, so there is no second list to
    /// disagree with: a pointer, an integer and a struct returned by value all
    /// go through this one door.
    pub(in crate::hir_codegen) fn arg(mut self, value: impl Into<Value<'ctx>>) -> Self {
        self.args.push(value);
        self
    }

    /// Declare the function and emit the call. `Some(value)` when the callee
    /// returns a basic value, `None` for void; a caller built through
    /// [`Self::shaped`] wants [`Self::build_basic`], which names the symbol in
    /// its diagnostic.
    ///
    /// # Errors
    /// For a catalogued symbol, [`msg::runtime_arg_count_off_catalogue`] or
    /// [`msg::runtime_arg_type_off_catalogue`] when the values do not match the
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
        // The callee may write through a pointer it was handed, and a stdlib
        // native may `realloc` the buffer behind one; invalidating at this one
        // emission point means no site can forget.
        cg.clear_local_load_cache();
        Ok(downcast::call_site_basic(site))
    }

    /// [`Self::build`] for a callee that must return a value; the error names
    /// the symbol, so no site needs its own constant.
    pub(in crate::hir_codegen) fn build_basic(
        self,
        label: &str,
    ) -> Result<Value<'ctx>, CodegenError> {
        let symbol = self.symbol.to_string();
        self.build(label)?
            .ok_or_else(|| internal_err(msg::runtime_basic_call_returned_void(&symbol)))
    }
}

/// Refuse arguments that are not what the declared function takes. Possible
/// only because the declaration comes from the catalogue: a signature assembled
/// out of the values agrees with any set of them.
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

impl<'ctx> ProgramCodegen<'ctx, '_> {
    /// The pointer to `msg`'s NUL-terminated global, minted once per distinct
    /// message: the guard blocks below and the kernel's allocation refusal check
    /// hand messages to the same abort, and two globals would duplicate the
    /// string in every binary that allocates.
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

/// Emit `axle_panic_msg(msg_ptr); unreachable;` at the builder position.
///
/// For codegen-synthesised guards (array size, signed-div overflow, …) whose
/// error is not a user-throwable exception: `axle_unhandled_exception` would
/// report an exception that was never in flight.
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

/// The names a runtime guard gives its IR.
#[derive(Clone, Copy)]
pub(in crate::hir_codegen) struct GuardLabels<'a> {
    /// The block holding the abort.
    pub(in crate::hir_codegen) panic: &'a str,
    /// The block execution continues in.
    pub(in crate::hir_codegen) ok: &'a str,
    /// The `axle_panic_msg` call's name.
    pub(in crate::hir_codegen) abort: &'a str,
}

/// Emit a runtime guard (array size, signed div-by-zero, overflow, null-deref,
/// bounds), so the branch-weight profile and panic-block shape stay consistent:
///
/// ```text
/// if bad { axle_panic_msg(panic_msg); unreachable; }
/// // builder positioned at the ok continuation
/// ```
///
/// `bad` is the i1 condition, `true` meaning panic.
pub(in crate::hir_codegen) fn emit_runtime_guard<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    bad: Cond<'ctx>,
    labels: GuardLabels<'_>,
    panic_msg: &str,
) -> Result<(), CodegenError> {
    let blocks = SplitLabels {
        abort_block: labels.panic,
        ok_block: labels.ok,
    };
    emit_guard_with(cg, bad, &blocks, |cg| {
        emit_panic_msg(cg, panic_msg, labels.abort)
    })
}

/// Shared skeleton for a runtime guard: `if bad { <fill_panic>; unreachable }`,
/// with the builder left on the ok continuation. `fill_panic` emits the abort
/// body and the terminating `unreachable`.
///
/// **No `@llvm.assume(!bad)` is emitted.** The panic arm ends in `unreachable`,
/// so the branch already says `bad` is false in every block the ok arm
/// dominates; an assume restating it is a value, an `xor` and a call carrying
/// nothing new. An assume belongs where a check was *elided* and the fact has no
/// other carrier (`expr::args`).
fn emit_guard_with<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    bad: Cond<'ctx>,
    blocks: &SplitLabels<'_>,
    fill_panic: impl FnOnce(&mut ProgramCodegen<'ctx, 'hir>) -> Result<(), CodegenError>,
) -> Result<(), CodegenError> {
    // The kernel's guard skeleton, shared with `guard_index` and the narrowing
    // window. `None` is the fold of a compare that cannot be true: nothing was
    // emitted and the builder stands where it did.
    let Some(split) = cg.ir().guard_split(bad, blocks)? else {
        return Ok(());
    };

    // The builder stands in the panic block; the kernel's receipt moves on to
    // the ok path. The branch itself carries the invariant downstream (a
    // `count <= 0` guard leaves every later `count` known-positive).
    fill_panic(cg)?;
    let br = cg.ir().resume_after_guard(split);

    // Without the profile LLVM weighs the abort as likely, leaving the panic
    // block inline and stretching the I-cache window around every check.
    branch_weights::attach(cg.md(), br, BranchProfile::RuntimeErrorGuard)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use axle_common::IntBits;
    use axle_hir::stdlib_metadata::StdlibMetadata;
    use axle_hir::HirProgram;

    use axle_codegen_llvm_kernel::calls::FnParams;
    use axle_codegen_llvm_kernel::compare::{IntCmp, OrderRel};
    use axle_codegen_llvm_kernel::ir::{Addr, Context};
    use axle_codegen_llvm_kernel::widths::SignFill;

    use super::*;

    /// The bound a guard compares its loaded value against.
    const GUARD_LIMIT: u64 = 16;

    /// The two operands of a compare the builder folds to a constant false.
    const FOLDED_LHS: u64 = 5;
    const FOLDED_RHS: u64 = 0;

    /// Shaped-call symbols with no catalogue row, one per return shape.
    const UNCATALOGUED_HANDLE: &str = "axle_test_shaped_handle";
    const UNCATALOGUED_PAIR: &str = "axle_test_shaped_pair";

    /// Emits a guard on a value loaded at run time, the shape a real bounds or
    /// overflow check takes, and answers the module's IR.
    fn guard_on_a_loaded_value<'ctx, 'hir>(cg: &mut ProgramCodegen<'ctx, 'hir>) -> String {
        let null = cg.pointer_type().const_null();
        let addr = Addr::assume(null, cg.types().int(IntBits::B64));
        let loaded = cg
            .ir()
            .load_int_at(addr, "guard.raw")
            .expect("the load must lower");
        let limit = cg
            .types()
            .int(IntBits::B64)
            .const_bits(GUARD_LIMIT, SignFill::Zeroed);
        let bad = cg
            .ir()
            .int_compare(IntCmp::unsigned(OrderRel::Lt), loaded, limit, "guard.bad")
            .expect("the compare must lower");
        emit_runtime_guard(
            cg,
            bad,
            GuardLabels {
                panic: "guard.panic",
                ok: "guard.ok",
                abort: "guard.abort",
            },
            "boom",
        )
        .expect("the guard must lower");
        cg.mcg.module.ir_text()
    }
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
    /// before it nor reloads the chunk after it. A row that may (`axle_await`,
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
        RuntimeCall::new(&mut cg, symbol::AWAIT)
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

    /// Two calls to one symbol share a single declaration: a second declaration
    /// would be renamed by the module and the call would reach a different symbol.
    #[test]
    fn test_runtime_call_declares_a_symbol_once_across_two_calls() {
        let context = Context::new();
        let hir = HirProgram::default();
        let mut cg = fresh_in_function(&context, &hir);
        let ptr = cg.pointer_type().const_null();
        RuntimeCall::new(&mut cg, symbol::FREE)
            .arg(ptr)
            .build(labels::LL_NOOP)
            .expect("the first free lowers");
        RuntimeCall::new(&mut cg, symbol::FREE)
            .arg(ptr)
            .build(labels::LL_NOOP)
            .expect("the second free lowers");
        let ir = cg.mcg.module.ir_text();
        let declared = ir
            .lines()
            .filter(|line| {
                line.starts_with("declare") && line.contains(&format!("@{}(", symbol::FREE))
            })
            .count();
        assert_eq!(
            declared, 1,
            "one declaration per runtime symbol — IR:\n{ir}"
        );
    }

    /// A call with fewer values than the catalogue row declares is refused, not
    /// emitted against a signature the callee does not have.
    #[test]
    fn test_runtime_call_with_a_missing_argument_is_refused_as_internal() {
        let context = Context::new();
        let hir = HirProgram::default();
        let mut cg = fresh_in_function(&context, &hir);
        let result = RuntimeCall::new(&mut cg, symbol::FREE).build(labels::LL_NOOP);
        assert!(
            matches!(result, Err(CodegenError::Internal { .. })),
            "a free with no pointer is an off-catalogue call"
        );
    }

    /// A value of a width the row does not declare is refused: the parameter
    /// type comes from the row, not from the value.
    #[test]
    fn test_runtime_call_with_an_argument_of_the_wrong_width_is_refused() {
        let context = Context::new();
        let hir = HirProgram::default();
        let mut cg = fresh_in_function(&context, &hir);
        let flag = cg.types().int(IntBits::B32).const_zero();
        let result = RuntimeCall::new(&mut cg, symbol::FREE)
            .arg(flag)
            .build(labels::LL_NOOP);
        assert!(
            matches!(result, Err(CodegenError::Internal { .. })),
            "an i32 passed where the row declares a pointer is off-catalogue"
        );
    }

    /// A catalogued callee with a value return hands that value back to the caller.
    #[test]
    fn test_runtime_call_build_returns_the_value_of_a_basic_callee() {
        let context = Context::new();
        let hir = HirProgram::default();
        let mut cg = fresh_in_function(&context, &hir);
        let result = RuntimeCall::new(&mut cg, symbol::HAS_EXCEPTION).build(labels::LL_NOOP);
        assert!(
            matches!(result, Ok(Some(_))),
            "the exception poll returns a value"
        );
    }

    /// A catalogued void callee answers `None`, not a value the caller would have
    /// to invent.
    #[test]
    fn test_runtime_call_build_returns_none_for_a_void_callee() {
        let context = Context::new();
        let hir = HirProgram::default();
        let mut cg = fresh_in_function(&context, &hir);
        let ptr = cg.pointer_type().const_null();
        let result = RuntimeCall::new(&mut cg, symbol::FREE)
            .arg(ptr)
            .build(labels::LL_NOOP);
        assert!(matches!(result, Ok(None)), "free returns nothing");
    }

    /// A value beyond the row's parameter count is refused, not appended to a
    /// signature that has no place for it.
    #[test]
    fn test_runtime_call_with_an_extra_argument_is_refused_as_internal() {
        let context = Context::new();
        let hir = HirProgram::default();
        let mut cg = fresh_in_function(&context, &hir);
        let ptr = cg.pointer_type().const_null();
        let result = RuntimeCall::new(&mut cg, symbol::FREE)
            .arg(ptr)
            .arg(ptr)
            .build(labels::LL_NOOP);
        assert!(
            matches!(result, Err(CodegenError::Internal { .. })),
            "a free with two pointers is an off-catalogue call"
        );
    }

    /// A shaped call declares the symbol with the pointer return the caller named,
    /// over the parameter type the argument carries.
    #[test]
    fn test_runtime_call_shaped_handle_declares_a_pointer_return() {
        let context = Context::new();
        let hir = HirProgram::default();
        let mut cg = fresh_in_function(&context, &hir);
        let ptr = cg.pointer_type().const_null();
        RuntimeCall::shaped(&mut cg, UNCATALOGUED_HANDLE, ShapedReturn::Handle)
            .arg(ptr)
            .build_basic(labels::LL_NOOP)
            .expect("the shaped call must lower");
        let ir = cg.mcg.module.ir_text();
        assert!(
            ir.contains(&format!("declare ptr @{UNCATALOGUED_HANDLE}(ptr)")),
            "{ir}"
        );
    }

    /// The register-pair return is declared as the two-word aggregate, not as a
    /// pointer or a single word.
    #[test]
    fn test_runtime_call_shaped_word_pair_declares_a_two_word_aggregate() {
        let context = Context::new();
        let hir = HirProgram::default();
        let mut cg = fresh_in_function(&context, &hir);
        let ptr = cg.pointer_type().const_null();
        RuntimeCall::shaped(&mut cg, UNCATALOGUED_PAIR, ShapedReturn::WordPair)
            .arg(ptr)
            .build_basic(labels::LL_NOOP)
            .expect("the shaped call must lower");
        let ir = cg.mcg.module.ir_text();
        assert!(
            ir.contains(&format!("declare {{ i64, i64 }} @{UNCATALOGUED_PAIR}(ptr)")),
            "{ir}"
        );
    }

    /// The panic emitter closes its block with `unreachable`, so nothing after the
    /// abort is reachable.
    #[test]
    fn test_emit_panic_msg_ends_the_block_with_unreachable() {
        let context = Context::new();
        let hir = HirProgram::default();
        let mut cg = fresh_in_function(&context, &hir);
        emit_panic_msg(&mut cg, "boom", labels::LL_NOOP).expect("the panic must lower");
        let ir = cg.mcg.module.ir_text();
        assert!(ir.contains("unreachable"), "{ir}");
        assert!(ir.contains(&format!("@{}(", symbol::PANIC_MSG)), "{ir}");
    }

    /// Distinct messages each intern one global, and a repeated message reuses its
    /// own rather than adding a third.
    #[test]
    fn test_panic_message_ptr_interns_each_distinct_text_once() {
        let context = Context::new();
        let hir = HirProgram::default();
        let mut cg = fresh_in_function(&context, &hir);
        cg.panic_message_ptr("first message")
            .expect("the first message interns");
        cg.panic_message_ptr("second message")
            .expect("the second message interns");
        cg.panic_message_ptr("first message")
            .expect("the repeat resolves");
        assert_eq!(cg.mcg.cstring_cache.len(), 2);
    }

    /// The guard branches to its named abort block on the bad edge, so the abort
    /// is reached only when the condition holds.
    #[test]
    fn test_emit_runtime_guard_branches_to_the_panic_block_on_the_bad_edge() {
        let context = Context::new();
        let hir = HirProgram::default();
        let mut cg = fresh_in_function(&context, &hir);
        let ir = guard_on_a_loaded_value(&mut cg);
        assert!(
            ir.contains("br i1 %guard.bad, label %guard.panic, label %guard.ok"),
            "{ir}"
        );
        assert!(ir.contains(&format!("@{}(", symbol::PANIC_MSG)), "{ir}");
    }

    /// The guard's branch carries the error profile, which keeps the abort out of
    /// the hot path.
    #[test]
    fn test_emit_runtime_guard_branch_carries_the_error_profile() {
        let context = Context::new();
        let hir = HirProgram::default();
        let mut cg = fresh_in_function(&context, &hir);
        let ir = guard_on_a_loaded_value(&mut cg);
        assert!(
            ir.lines()
                .any(|line| line.contains("br i1 %guard.bad") && line.contains("!prof")),
            "{ir}"
        );
    }

    /// A guard whose compare folds to false emits nothing: there is no abort to
    /// reach, so neither a block nor a call is written.
    #[test]
    fn test_emit_runtime_guard_on_a_constant_false_compare_emits_no_abort() {
        let context = Context::new();
        let hir = HirProgram::default();
        let mut cg = fresh_in_function(&context, &hir);
        let lhs = cg
            .types()
            .int(IntBits::B64)
            .const_bits(FOLDED_LHS, SignFill::Zeroed);
        let rhs = cg
            .types()
            .int(IntBits::B64)
            .const_bits(FOLDED_RHS, SignFill::Zeroed);
        let bad = cg
            .ir()
            .int_compare(IntCmp::unsigned(OrderRel::Lt), lhs, rhs, "guard.bad")
            .expect("the compare must lower");
        emit_runtime_guard(
            &mut cg,
            bad,
            GuardLabels {
                panic: "guard.panic",
                ok: "guard.ok",
                abort: "guard.abort",
            },
            "boom",
        )
        .expect("the guard must lower");
        let ir = cg.mcg.module.ir_text();
        assert!(!ir.contains("guard.panic"), "{ir}");
        assert!(!ir.contains(&format!("@{}(", symbol::PANIC_MSG)), "{ir}");
    }
}

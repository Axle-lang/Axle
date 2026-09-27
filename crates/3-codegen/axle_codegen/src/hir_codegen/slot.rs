//! Local / param binding storage classification.
//!
//! Function-scoped bindings live in two vec-backed maps —
//! `state.bindings.locals: DenseMap<LocalSlot>` and
//! `state.bindings.params: DenseMap<ParamSlot>` (vec-backed because
//! ids are monotone). Each slot enum carries the Direct-vs-Alloca
//! distinction, so every reader goes through a `match` the borrow /
//! IR shape guards exhaustively rather than cascading lookups across
//! separate alloca / SSA maps. A future refactor that introduces a
//! third storage class (`Phi`, `Captured`, …) breaks every site that
//! hasn't opted in.
//!
//! `as_alloca` is the write-side accessor — `Direct` is by construction
//! immutable (only set by `param_analysis::mutated_param_ids` for
//! never-written params, and by `lower::for_of_range` for the
//! induction variable that sema marks `Const`). Asking for the
//! alloca of a `Direct` slot is a sema bug and surfaces as
//! [`CodegenError::Internal`].

use axle_codegen_kernel::ir::{Addr, FnBuilder, Value};

use crate::error::{internal_err, msg, CodegenError};

/// Storage classification for a `LocalId`. Either the binding lives
/// as a direct SSA value (immutable, no alloca) or behind an entry-block
/// alloca (mutable / address-taken — the canonical shape).
#[derive(Clone, Copy, Debug)]
pub(crate) enum LocalSlot<'ctx> {
    /// Bound once via SSA — no alloca was emitted. Reads return the
    /// value verbatim; writes are forbidden (the binding is `Const`
    /// at the HIR level: today, for-of induction variables).
    Direct(Value<'ctx>),
    /// Bound to an entry-block alloca, **with the type it was created at**.
    /// Reads emit `load`; writes emit `store`; `&local` returns the alloca
    /// pointer directly.
    ///
    /// The type is carried rather than re-derived, because the two derivations
    /// disagreed: `let a : i32[] = i32[8](0)` allocas at the declared dynamic
    /// type — a pointer — while `HirLocal::ty` answered the static `i32[8]`, so
    /// a write resolved through the binding addressed a `[8 x i32]` that is not
    /// what is there. One record, made where the slot is made.
    Alloca(Addr<'ctx>),
}

impl<'ctx> LocalSlot<'ctx> {
    /// Read the bound value. For `Direct` returns the cached SSA
    /// value; for `Alloca` emits a `load llvm_ty, alloca`.
    ///
    /// Today's only call site is `locals::load_local`, which prefers
    /// to inline the match so the per-block load cache short-circuits
    /// before the `Alloca` branch emits the IR. Kept as a method for
    /// symmetry with `ParamSlot::read` and so future callers (e.g.
    /// a generic "read this binding" helper) don't have to re-derive
    /// the dispatch.
    #[allow(dead_code)]
    pub(in crate::hir_codegen) fn read(
        &self,
        fb: FnBuilder<'ctx, '_>,
        label: &str,
    ) -> Result<Value<'ctx>, CodegenError> {
        match self {
            LocalSlot::Direct(v) => Ok(*v),
            LocalSlot::Alloca(a) => fb.load_at(*a, label).map_err(Into::into),
        }
    }

    /// Resolve to the backing alloca. Fails loudly on `Direct` —
    /// writing through (or taking the address of) an immutable
    /// SSA binding is a sema bug; the diagnostic path runs through
    /// `param_analysis` and `lower::for_of_range` which both mark
    /// their respective bindings `Const`.
    pub(in crate::hir_codegen) fn as_alloca(&self) -> Result<Addr<'ctx>, CodegenError> {
        match self {
            LocalSlot::Alloca(a) => Ok(*a),
            LocalSlot::Direct(_) => Err(internal_err(msg::DIRECT_LOCAL_ADDR_OF)),
        }
    }
}

/// Storage classification for a `ParamId`. Mirrors [`LocalSlot`] but
/// distinguishable in the type system so the four insert sites in
/// `bind_parameters` can't accidentally swap maps.
#[derive(Clone, Copy, Debug)]
pub(crate) enum ParamSlot<'ctx> {
    /// Read-only param — `param_analysis::mutated_param_ids` proved
    /// no body writes through it and no body takes its address. The
    /// LLVM `FunctionValue` parameter is the SSA value verbatim.
    Direct(Value<'ctx>),
    /// Mutated or address-taken param — bound to an entry-block alloca
    /// initialised from the incoming SSA value, with the type it was created
    /// at. See [`LocalSlot::Alloca`].
    Alloca(Addr<'ctx>),
}

impl<'ctx> ParamSlot<'ctx> {
    pub(in crate::hir_codegen) fn read(
        &self,
        fb: FnBuilder<'ctx, '_>,
        label: &str,
    ) -> Result<Value<'ctx>, CodegenError> {
        match self {
            ParamSlot::Direct(v) => Ok(*v),
            ParamSlot::Alloca(a) => fb.load_at(*a, label).map_err(Into::into),
        }
    }

    pub(in crate::hir_codegen) fn as_alloca(&self) -> Result<Addr<'ctx>, CodegenError> {
        match self {
            ParamSlot::Alloca(a) => Ok(*a),
            ParamSlot::Direct(_) => Err(internal_err(msg::DIRECT_PARAM_ADDR_OF)),
        }
    }
}

#[cfg(test)]
mod tests {
    //! Unit guards on the slot abstraction. The integration coverage
    //! lives in the codegen test suite (every existing `samples.rs`
    //! sample exercises the read/write paths through these slots);
    //! the asserts here pin down the *type-level* invariants that
    //! make those tests possible.

    use axle_common::IntBits;

    use axle_codegen_kernel::calls::FnParams;
    use axle_codegen_kernel::ir::Context;

    use super::*;
    use crate::error::CodegenError;
    use crate::labels;
    use axle_codegen_kernel::widths::SignFill;

    /// Writing through a `LocalSlot::Direct` must fail loudly with
    /// `CodegenError::Internal`. Pre-fix, the cascade
    /// `direct_locals.get().or_else(locals.get())` simply fell
    /// through to a stale `Internal("not bound")` from a different
    /// site; the new behaviour names the mistake.
    #[test]
    fn direct_local_rejects_alloca_request() {
        let ctx = Context::new();
        let i32_ty = ctx.types().int(IntBits::B32);
        let v = i32_ty.const_bits(7, SignFill::Zeroed);
        let slot = LocalSlot::Direct(v.into());
        match slot.as_alloca() {
            Err(CodegenError::Internal { .. }) => {}
            other => panic!("expected Internal err, got {other:?}"),
        }
    }

    #[test]
    fn alloca_local_returns_pointer() {
        let ctx = Context::new();
        let module = ctx.open_module(labels::LL_TEST_MODULE);
        let void_fn = module.declare_function(
            labels::LL_TEST_FN,
            FnParams::new().fn_type_void(ctx.types()),
            None,
        );
        let builder = ctx.open_builder();
        let ir = builder.ir();
        ir.position(ir.append_in(void_fn, labels::LL_ENTRY_BB));
        let alloca = ir
            .alloca_in_entry(ctx.types().int(IntBits::B32), labels::LL_TEST_LOCAL)
            .unwrap();
        let addr = Addr::assume(alloca, ctx.types().int(IntBits::B32));
        let slot = LocalSlot::Alloca(addr);
        let back = slot.as_alloca().unwrap();
        assert_eq!(
            back.ptr(),
            alloca,
            "an Alloca slot must round-trip its pointer"
        );
        assert_eq!(
            back.holds(),
            ctx.types().int(IntBits::B32).into(),
            "and the type it was created at — the whole reason the slot keeps one"
        );
        // Reading the slot should emit a single `load` instruction, at the
        // slot's own width: the caller no longer supplies one to get wrong.
        slot.read(builder.ir(), labels::LL_TEST_LOAD_TMP).unwrap();
    }

    #[test]
    fn direct_param_rejects_alloca_request() {
        let ctx = Context::new();
        let v = ctx
            .types()
            .int(IntBits::B32)
            .const_bits(42, SignFill::Zeroed);
        let slot = ParamSlot::Direct(v.into());
        assert!(matches!(
            slot.as_alloca(),
            Err(CodegenError::Internal { .. })
        ));
    }
}

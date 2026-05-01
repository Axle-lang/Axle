//! Local / param binding storage classification.
//!
//! Audit C-02 / I-03 / B-06: codegen used to keep four maps for
//! function-scoped bindings —
//!
//! * `state.locals      : HashMap<u32, PointerValue>`   (alloca-backed)
//! * `state.direct_locals: HashMap<u32, BasicValueEnum>` (SSA direct)
//! * `state.params      : HashMap<u32, PointerValue>`
//! * `state.direct_params: HashMap<u32, BasicValueEnum>`
//!
//! and every reader had to cascade `direct_*.get().or_else(*.get())`,
//! with the failure mode of inverting the order or forgetting one of
//! the cascades surfacing as silent miscompilation. Three cascades
//! lived in `expr.rs::load_local/load_param`, `mem.rs::receiver_base_ptr`,
//! `assignment.rs::lvalue_ptr` / `addr_of`, plus `aggregates.rs::this_expr`.
//!
//! Fold the four maps into two (`state.locals: HashMap<u32, LocalSlot>`,
//! `state.params: HashMap<u32, ParamSlot>`) and let the enum carry the
//! Direct-vs-Alloca distinction. The compiler then forces every reader
//! through a `match` that the borrow / IR shape guards exhaustively;
//! a future refactor that introduces a third storage class
//! (`Phi`, `Captured`, …) breaks every site that hasn't opted in.
//!
//! `as_alloca` is the write-side accessor — `Direct` is by construction
//! immutable (only set by `param_analysis::mutated_param_ids` for
//! never-written params, and by `loops::for_of_range` for the
//! induction variable that sema marks `Const`). Asking for the
//! alloca of a `Direct` slot is a sema bug and surfaces as
//! [`CodegenError::Internal`].

use crate::error::{internal_err, CodegenError};
use inkwell::builder::Builder;
use inkwell::types::BasicTypeEnum;
use inkwell::values::{BasicValueEnum, PointerValue};

/// Storage classification for a `LocalId`. Either the binding lives
/// as a direct SSA value (immutable, no alloca) or behind an entry-block
/// alloca (mutable / address-taken — the canonical shape).
#[derive(Clone, Copy, Debug)]
pub(crate) enum LocalSlot<'ctx> {
    /// Bound once via SSA — no alloca was emitted. Reads return the
    /// value verbatim; writes are forbidden (the binding is `Const`
    /// at the HIR level: today, for-of induction variables).
    Direct(BasicValueEnum<'ctx>),
    /// Bound to an entry-block alloca. Reads emit `load`; writes
    /// emit `store`; `&local` returns the alloca pointer directly.
    Alloca(PointerValue<'ctx>),
}

impl<'ctx> LocalSlot<'ctx> {
    /// Read the bound value. For `Direct` returns the cached SSA
    /// value; for `Alloca` emits a `load llvm_ty, alloca`.
    ///
    /// Today's only call site is `expr::load_local`, which prefers
    /// to inline the match so the per-block load cache short-circuits
    /// before the `Alloca` branch emits the IR. Kept as a method for
    /// symmetry with `ParamSlot::read` and so future callers (e.g.
    /// a generic "read this binding" helper) don't have to re-derive
    /// the dispatch.
    #[allow(dead_code)]
    pub(crate) fn read(
        &self,
        builder: &Builder<'ctx>,
        llvm_ty: BasicTypeEnum<'ctx>,
        label: &str,
    ) -> Result<BasicValueEnum<'ctx>, CodegenError> {
        match self {
            LocalSlot::Direct(v) => Ok(*v),
            LocalSlot::Alloca(p) => builder.build_load(llvm_ty, *p, label).map_err(Into::into),
        }
    }

    /// Resolve to the backing alloca. Fails loudly on `Direct` —
    /// writing through (or taking the address of) an immutable
    /// SSA binding is a sema bug; the diagnostic path runs through
    /// `param_analysis` and `loops::for_of_range` which both mark
    /// their respective bindings `Const`.
    pub(crate) fn as_alloca(&self) -> Result<PointerValue<'ctx>, CodegenError> {
        match self {
            LocalSlot::Alloca(p) => Ok(*p),
            LocalSlot::Direct(_) => Err(internal_err(
                "attempted to take the address of (or write through) a Direct local — \
                 sema marked this binding immutable; param_analysis / for_of_range \
                 should never have routed a mutable-or-address-taken local here",
            )),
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
    Direct(BasicValueEnum<'ctx>),
    /// Mutated or address-taken param — bound to an entry-block
    /// alloca initialised from the incoming SSA value.
    Alloca(PointerValue<'ctx>),
}

impl<'ctx> ParamSlot<'ctx> {
    pub(crate) fn read(
        &self,
        builder: &Builder<'ctx>,
        llvm_ty: BasicTypeEnum<'ctx>,
        label: &str,
    ) -> Result<BasicValueEnum<'ctx>, CodegenError> {
        match self {
            ParamSlot::Direct(v) => Ok(*v),
            ParamSlot::Alloca(p) => builder.build_load(llvm_ty, *p, label).map_err(Into::into),
        }
    }

    pub(crate) fn as_alloca(&self) -> Result<PointerValue<'ctx>, CodegenError> {
        match self {
            ParamSlot::Alloca(p) => Ok(*p),
            ParamSlot::Direct(_) => Err(internal_err(
                "attempted to take the address of (or write through) a Direct param — \
                 sema marked this parameter read-only; param_analysis should never \
                 have routed a mutable-or-address-taken param here",
            )),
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

    use super::*;
    use crate::error::CodegenError;
    use inkwell::context::Context;

    /// Writing through a `LocalSlot::Direct` must fail loudly with
    /// `CodegenError::Internal`. Pre-fix, the cascade
    /// `direct_locals.get().or_else(locals.get())` simply fell
    /// through to a stale `Internal("not bound")` from a different
    /// site; the new behaviour names the mistake.
    #[test]
    fn direct_local_rejects_alloca_request() {
        let ctx = Context::create();
        let i32_ty = ctx.i32_type();
        let v = i32_ty.const_int(7, false);
        let slot = LocalSlot::Direct(v.into());
        match slot.as_alloca() {
            Err(CodegenError::Internal { .. }) => {}
            other => panic!("expected Internal err, got {other:?}"),
        }
    }

    #[test]
    fn alloca_local_returns_pointer() {
        let ctx = Context::create();
        let module = ctx.create_module("t");
        let void_fn = module.add_function("f", ctx.void_type().fn_type(&[], false), None);
        let bb = ctx.append_basic_block(void_fn, "entry");
        let builder = ctx.create_builder();
        builder.position_at_end(bb);
        let alloca = builder.build_alloca(ctx.i32_type(), "x").unwrap();
        let slot = LocalSlot::Alloca(alloca);
        assert_eq!(
            slot.as_alloca().unwrap(),
            alloca,
            "Alloca slot must round-trip its pointer"
        );
        // Reading the slot should emit a single `load` instruction.
        slot.read(&builder, ctx.i32_type().into(), "load.tmp")
            .unwrap();
    }

    #[test]
    fn direct_param_rejects_alloca_request() {
        let ctx = Context::create();
        let v = ctx.i32_type().const_int(42, false);
        let slot = ParamSlot::Direct(v.into());
        assert!(matches!(
            slot.as_alloca(),
            Err(CodegenError::Internal { .. })
        ));
    }
}

//! Local / param binding storage classification.
//!
//! Function-scoped bindings live in two dense maps (`state.bindings.locals` and
//! `.params`, dense because sema mints ids monotonically). Each slot enum carries
//! the Direct-vs-Alloca distinction, so every reader goes through an exhaustive
//! `match` and a third storage class breaks every site that has not opted in.
//!
//! `Direct` is immutable by construction: sema's `slot_class` stamps it for a
//! binding no statement rebinds and no site takes the address of (the for-of
//! induction variable is bound `Direct` outright). Asking for the alloca of a
//! `Direct` slot is a sema bug and surfaces as [`CodegenError::Internal`].

use axle_codegen_llvm_kernel::ir::{Addr, FnBuilder, Value};

use crate::error::{internal_err, msg, CodegenError};

/// Where a `LocalId` lives: a direct SSA value (immutable, no alloca) or an
/// entry-block alloca (mutable or address-taken, the canonical shape).
#[derive(Clone, Copy, Debug)]
pub(crate) enum LocalSlot<'ctx> {
    /// Bound once via SSA, with no alloca. Reads return the value verbatim; a
    /// write or address-of is a sema bug, since `Direct` is stamped only for a
    /// binding proved immutable.
    Direct(Value<'ctx>),
    /// Bound to an entry-block alloca, **with the type it was created at**.
    ///
    /// The type is carried because `let a : i32[] = i32[8](0)` allocas at the
    /// declared dynamic type (a pointer) while `HirLocal::ty` answers the static
    /// `i32[8]`, so a write through the binding would address a `[8 x i32]` that
    /// is not there.
    Alloca(Addr<'ctx>),
}

impl<'ctx> LocalSlot<'ctx> {
    /// The backing alloca; `Direct` is refused, since `slot_class` stamps it only
    /// where no write and no `&` exist.
    pub(in crate::hir_codegen) fn as_alloca(&self) -> Result<Addr<'ctx>, CodegenError> {
        match self {
            LocalSlot::Alloca(a) => Ok(*a),
            LocalSlot::Direct(_) => Err(internal_err(msg::DIRECT_LOCAL_ADDR_OF)),
        }
    }
}

/// Where a `ParamId` lives. Mirrors [`LocalSlot`] as a distinct type so the two
/// maps cannot be swapped by accident.
#[derive(Clone, Copy, Debug)]
pub(crate) enum ParamSlot<'ctx> {
    /// Read-only param: `slot_class` proved no statement writes it or takes its
    /// address, so the incoming SSA value is used verbatim.
    Direct(Value<'ctx>),
    /// Mutated or address-taken param, bound to an entry-block alloca initialised
    /// from the incoming value, with the type it was created at (see
    /// [`LocalSlot::Alloca`]). A by-address parameter is also an `Alloca`, but the
    /// slot is the incoming pointer itself, the caller's storage, and nothing is
    /// copied into it.
    Alloca(Addr<'ctx>),
}

impl<'ctx> ParamSlot<'ctx> {
    /// The parameter's current value: the SSA value, or a load from its alloca.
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

    /// The backing alloca; `Direct` is refused as for [`LocalSlot::as_alloca`].
    pub(in crate::hir_codegen) fn as_alloca(&self) -> Result<Addr<'ctx>, CodegenError> {
        match self {
            ParamSlot::Alloca(a) => Ok(*a),
            ParamSlot::Direct(_) => Err(internal_err(msg::DIRECT_PARAM_ADDR_OF)),
        }
    }
}

#[cfg(test)]
mod tests {
    //! Unit guards on the type-level invariants of the slots; the read/write
    //! paths through them are covered by the codegen sample suite.

    use axle_common::IntBits;

    use axle_codegen_llvm_kernel::calls::FnParams;
    use axle_codegen_llvm_kernel::ir::Context;

    use super::*;
    use crate::error::CodegenError;
    use crate::labels;
    use axle_codegen_llvm_kernel::widths::SignFill;

    /// Asking a `LocalSlot::Direct` for its alloca fails with
    /// `CodegenError::Internal` naming the mistake.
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
            "and the type it was created at, the reason the slot keeps one"
        );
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

    /// A read-only parameter is the incoming SSA value, so reading it emits no load.
    #[test]
    fn test_param_slot_direct_read_emits_no_load() {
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
        let value = ctx
            .types()
            .int(IntBits::B32)
            .const_bits(42, SignFill::Zeroed);
        let slot = ParamSlot::Direct(value.into());
        let read = slot
            .read(ir, labels::LL_TEST_LOCAL)
            .expect("a direct parameter reads");
        assert_eq!(read.repr(), ctx.types().int(IntBits::B32).into());
        assert!(
            !module.ir_text().contains("load"),
            "a direct parameter must not be loaded from anywhere"
        );
    }

    /// A mutated parameter lives in its alloca, so reading it loads from the slot.
    #[test]
    fn test_param_slot_alloca_read_loads_from_the_slot() {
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
        let slot = ParamSlot::Alloca(Addr::assume(alloca, ctx.types().int(IntBits::B32)));
        slot.read(ir, labels::LL_TEST_LOCAL)
            .expect("an alloca parameter reads");
        assert!(
            module.ir_text().contains("load i32"),
            "an alloca-backed parameter is read through a load of its slot"
        );
    }
}

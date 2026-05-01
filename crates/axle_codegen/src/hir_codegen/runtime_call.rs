//! Thin builder around `ProgramCodegen::declare_runtime_fn` +
//! `build_call` that factors out the "lookup-or-declare runtime fn,
//! then invoke it" pattern shared by `misc::{refcount_inc,
//! refcount_dec, free_stmt, throw_stmt, synchronized_stmt}`.
//!
//! ## Argument shapes
//!
//! Audit P-CG-09: the typed shortcuts cover only the runtime ABI
//! shapes that exist today —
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
use crate::error::CodegenError;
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
    pub(crate) fn new(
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
    pub(crate) fn arg(
        mut self,
        value: BasicMetadataValueEnum<'ctx>,
        ty: BasicMetadataTypeEnum<'ctx>,
    ) -> Self {
        self.arg_vals.push(value);
        self.arg_tys.push(ty);
        self
    }

    /// Shortcut for a single pointer argument — the common case.
    pub(crate) fn arg_ptr(self, ptr: inkwell::values::PointerValue<'ctx>) -> Self {
        let ptr_ty = self.cg.context.ptr_type(AddressSpace::default());
        self.arg(
            BasicMetadataValueEnum::PointerValue(ptr),
            BasicMetadataTypeEnum::PointerType(ptr_ty),
        )
    }

    /// Shortcut for a single integer argument. Used by runtime
    /// allocators (`sizeof(T)` is an `i64`).
    pub(crate) fn arg_int(self, v: inkwell::values::IntValue<'ctx>) -> Self {
        let ty = v.get_type();
        self.arg(
            BasicMetadataValueEnum::IntValue(v),
            BasicMetadataTypeEnum::IntType(ty),
        )
    }

    /// Idempotently declare the function and emit the call.
    /// Returns `Some(value)` when the callee has a non-void return
    /// and LLVM produced a basic value for it; `None` for void.
    pub(crate) fn build(self, label: &str) -> Result<Option<BasicValueEnum<'ctx>>, CodegenError> {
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
        let fn_val: FunctionValue<'ctx> = cg.declare_runtime_fn(symbol, fn_ty);
        let site = cg.mcg.builder.build_call(fn_val, &arg_vals, label)?;
        Ok(site.try_as_basic_value().left())
    }
}

//! Thin builder around `HirCodegen::declare_runtime_fn` +
//! `build_call` that factors out the "lookup-or-declare runtime fn,
//! then invoke it" pattern shared by `misc::{refcount_inc,
//! refcount_dec, free_stmt, throw_stmt, synchronized_stmt}`.
//!
//! Audit v5 §16.4 / §18.2. Replaces five ad-hoc copies of the same
//! match-and-declare boilerplate with a single builder whose entry
//! points read as one expression per site.
//!
//! The builder is intentionally narrow: every existing runtime
//! primitive takes one pointer argument and returns either nothing
//! (`void`) or an `i32` / `ptr`. More exotic signatures can be
//! handled by `HirCodegen::declare_runtime_fn` directly — the
//! wrapper is only worth it for the recurring shape.

use super::HirCodegen;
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
    cg: &'cg mut HirCodegen<'ctx, 'hir>,
    symbol: &'cg str,
    ret: RuntimeReturn<'ctx>,
    arg_vals: Vec<BasicMetadataValueEnum<'ctx>>,
    arg_tys: Vec<BasicMetadataTypeEnum<'ctx>>,
}

impl<'cg, 'ctx, 'hir> RuntimeCall<'cg, 'ctx, 'hir> {
    pub(crate) fn new(
        cg: &'cg mut HirCodegen<'ctx, 'hir>,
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
    pub(crate) fn build(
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
        let fn_val: FunctionValue<'ctx> = cg.declare_runtime_fn(symbol, fn_ty);
        let site = cg.builder.build_call(fn_val, &arg_vals, label)?;
        Ok(site.try_as_basic_value().left())
    }
}

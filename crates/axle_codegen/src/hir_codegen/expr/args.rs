//! Argument-vector lowering helpers.
//!
//! Five+ codegen sites carried the same 4-line incantation:
//!
//! ```ignore
//! let mut lowered: Vec<BasicMetadataValueEnum<'ctx>> =
//!     Vec::with_capacity(args.len());
//! for a in args {
//!     lowered.push(cg.lower_expr(a)?.into());
//! }
//! ```
//!
//! Centralise the loop here. These helpers live as methods on
//! `ProgramCodegen` so every existing site can switch by deleting
//! the inline loop and calling `cg.lower_args(args)?`.

use super::ProgramCodegen;
use crate::error::CodegenError;
use crate::hir_codegen::ctx::resolve::ctx_hint;
use crate::hir_codegen::slot;
use crate::labels;
use axle_hir::{ArraySize, HirExpr, HirExprKind, HirType};
use inkwell::values::{BasicMetadataValueEnum, BasicValueEnum};

impl<'ctx, 'hir> ProgramCodegen<'ctx, 'hir> {
    /// Lower a slice of HIR expression args into the
    /// `BasicMetadataValueEnum` shape `Builder::build_call`
    /// expects. Single allocation with `Vec::with_capacity` so
    /// repeated `push` doesn't grow the vec.
    pub(in crate::hir_codegen) fn lower_args(
        &mut self,
        args: &[HirExpr],
    ) -> Result<Vec<BasicMetadataValueEnum<'ctx>>, CodegenError> {
        let mut out = Vec::with_capacity(args.len());
        for a in args {
            out.push(self.lower_arg(a)?.into());
        }
        Ok(out)
    }

    /// Variant that prepends one already-lowered value before the
    /// args — typical for method calls where the receiver is
    /// supplied separately and threaded as the first slot.
    pub(in crate::hir_codegen) fn lower_args_prepended(
        &mut self,
        first: BasicValueEnum<'ctx>,
        args: &[HirExpr],
    ) -> Result<Vec<BasicMetadataValueEnum<'ctx>>, CodegenError> {
        let mut out = Vec::with_capacity(args.len() + 1);
        out.push(first.into());
        for a in args {
            out.push(self.lower_arg(a)?.into());
        }
        Ok(out)
    }

    /// Lower a single argument, applying ABI shaping. Statically-
    /// sized inline arrays (`T[N]`) are passed as opaque pointers to
    /// their backing storage rather than aggregate values — see
    /// [`super::super::types::HirTypeMapper::param_abi_type`] for the
    /// rationale. Without this, the by-value path would force a full
    /// `[N x T]` SSA load at every call site and LLVM legalisation
    /// would expand it into one scalar load per element.
    fn lower_arg(
        &mut self,
        arg: &HirExpr,
    ) -> Result<BasicValueEnum<'ctx>, CodegenError> {
        if matches!(
            arg.ty,
            HirType::Array {
                size: ArraySize::Static(_),
                ..
            }
        ) {
            return self.array_arg_pointer(arg);
        }
        self.lower_expr(arg)
    }

    fn array_arg_pointer(
        &mut self,
        arg: &HirExpr,
    ) -> Result<BasicValueEnum<'ctx>, CodegenError> {
        match &arg.kind {
            HirExprKind::Local(id) => {
                let s = self.resolve_local(*id, ctx_hint::ADDR_OF)?;
                match s {
                    slot::LocalSlot::Alloca(p) => Ok(p.into()),
                    slot::LocalSlot::Direct(v) => Ok(v),
                }
            }
            HirExprKind::Param(id) => {
                let s = self.resolve_param(*id, ctx_hint::ADDR_OF)?;
                match s {
                    slot::ParamSlot::Direct(v) => Ok(v),
                    slot::ParamSlot::Alloca(p) => {
                        let ptr_ty = self.opaque_ptr_type();
                        Ok(self
                            .mcg
                            .builder
                            .build_load(ptr_ty, p, labels::LL_HEAP_PTR_LOAD)?)
                    }
                }
            }
            _ => {
                let v = self.lower_expr(arg)?;
                let ty = v.get_type();
                Ok(self.entry_alloca_init(ty, v, labels::LL_ADDROF_TMP)?.into())
            }
        }
    }
}

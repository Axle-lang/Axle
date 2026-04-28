//! Argument-vector lowering helpers — extracted from inline
//! repetition (audit W4.5 / D-02).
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
//! Centralise the loop here. Once W3.2's `EmitFnCtx<'ctx,'hir,'ef>`
//! lands, these helpers move there; until then they live as
//! methods on `ProgramCodegen` so every existing site can switch by
//! deleting the inline loop and calling `cg.lower_args(args)?`.

use super::ProgramCodegen;
use crate::error::CodegenError;
use axle_hir::HirExpr;
use inkwell::values::{BasicMetadataValueEnum, BasicValueEnum};

impl<'ctx, 'hir> ProgramCodegen<'ctx, 'hir> {
    /// Lower a slice of HIR expression args into the
    /// `BasicMetadataValueEnum` shape `Builder::build_call`
    /// expects. Single allocation with `Vec::with_capacity` so
    /// repeated `push` doesn't grow the vec.
    pub(crate) fn lower_args(
        &mut self,
        args: &[HirExpr],
    ) -> Result<Vec<BasicMetadataValueEnum<'ctx>>, CodegenError> {
        let mut out = Vec::with_capacity(args.len());
        for a in args {
            out.push(self.lower_expr(a)?.into());
        }
        Ok(out)
    }

    /// Variant that prepends one already-lowered value before the
    /// args — typical for method calls where the receiver is
    /// supplied separately and threaded as the first slot.
    pub(crate) fn lower_args_prepended(
        &mut self,
        first: BasicValueEnum<'ctx>,
        args: &[HirExpr],
    ) -> Result<Vec<BasicMetadataValueEnum<'ctx>>, CodegenError> {
        let mut out = Vec::with_capacity(args.len() + 1);
        out.push(first.into());
        for a in args {
            out.push(self.lower_expr(a)?.into());
        }
        Ok(out)
    }
}

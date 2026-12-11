//! Reading an enum's tag. Every producer (`aggregates::scoped_path`,
//! `aggregates::enum_ctor`) builds the tag-first layout, so only a read side
//! exists, for the places that want the discriminant rather than the value.

use axle_codegen_llvm_kernel::ir::Value;

use crate::error::CodegenError;
use crate::hir_codegen::ProgramCodegen;
use crate::labels;

/// The discriminant of an enum operand: field 0 of the aggregate, read the same
/// way by `ops::cmp` (enum `==`), `expr::match_expr` (variant patterns) and the
/// `EnumToInt` cast. An integer passes through, since a mixed comparison reaches
/// here with one side that is not the enum.
pub(in crate::hir_codegen) fn unwrap_enum_tag<'ctx>(
    cg: &ProgramCodegen<'ctx, '_>,
    v: Value<'ctx>,
) -> Result<Value<'ctx>, CodegenError> {
    match v.as_struct() {
        Some(sv) => Ok(cg.ir().extract_field(sv, 0, labels::LL_ENUM_TAG)?),
        None => Ok(v),
    }
}

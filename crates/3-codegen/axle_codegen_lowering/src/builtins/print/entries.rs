//! The four dispatcher entries of the print family.
//!
//! Each fixes a [`LineEnding`] and a [`PrintStream`] over the one variadic
//! [`lower_print`](super::lower_print), so the dispatcher's `fn(&mut C, &[A])`
//! shape is met without a runtime branch on the stream.

use axle_hir::expr::HirExpr;

use axle_codegen_llvm_kernel::ir::Value;

use super::{LineEnding, PrintStream};
use crate::error::CodegenError;
use crate::ProgramCodegen;

/// `print(a, b, …)` — variadic, no trailing newline, stdout. A thin free fn
/// so the variadic `print::lower_print` (which also takes a [`LineEnding`] and
/// a [`PrintStream`]) fits the dispatcher's `fn(&mut C, &[A])` shape; its three
/// siblings below are the other three corners of the same pair of axes.
pub(in crate::builtins) fn lower_print<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    args: &[HirExpr],
) -> Result<Value<'ctx>, CodegenError> {
    super::lower_print(cg, args, LineEnding::None, PrintStream::Stdout)
}

/// `println(a, b, …)` — variadic, appends a trailing newline, stdout.
pub(in crate::builtins) fn lower_println<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    args: &[HirExpr],
) -> Result<Value<'ctx>, CodegenError> {
    super::lower_print(cg, args, LineEnding::Newline, PrintStream::Stdout)
}

/// `eprint(a, b, …)` — variadic, no trailing newline, stderr.
pub(in crate::builtins) fn lower_eprint<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    args: &[HirExpr],
) -> Result<Value<'ctx>, CodegenError> {
    super::lower_print(cg, args, LineEnding::None, PrintStream::Stderr)
}

/// `eprintln(a, b, …)` — variadic, appends a trailing newline, stderr.
pub(in crate::builtins) fn lower_eprintln<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    args: &[HirExpr],
) -> Result<Value<'ctx>, CodegenError> {
    super::lower_print(cg, args, LineEnding::Newline, PrintStream::Stderr)
}

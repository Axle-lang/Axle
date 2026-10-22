//! The single integer-width reconciliation point of codegen.
//!
//! Entry: an `Int` and a target width plus the source's signedness witness.
//! Exit: an `Int` of the target width. Casts, arithmetic-operand coercion and
//! enum tag reconciliation all route here so two paths cannot pick different
//! opcodes for the same widening.

use axle_hir::ScalarSignedness;

use axle_codegen_kernel::ir::Int;
use axle_codegen_kernel::types::IntRepr;

use super::ProgramCodegen;
use crate::error::CodegenError;
use crate::labels;

impl<'ctx, 'hir> ProgramCodegen<'ctx, 'hir> {
    /// Reconcile `iv`'s width with `target`: identity when equal, `trunc`
    /// when wider, and on a widening the extension `signedness` names —
    /// `sext` for a signed source, `zext` for an unsigned one.
    ///
    /// The witness is a **parameter, not a derivation**: the high bits a
    /// widening invents are a fact about the source *type*, and an LLVM
    /// value's width cannot tell a `u32` from an `i32` (CONV-001). `i1` is
    /// the one case decided here rather than passed in — `bool` classifies
    /// as signed, and a `sext` would land `true` as `-1`.
    pub(in crate::hir_codegen) fn match_int_width(
        &self,
        iv: Int<'ctx>,
        target: IntRepr<'ctx>,
        signedness: ScalarSignedness,
    ) -> Result<Int<'ctx>, CodegenError> {
        let got = iv.bits();
        let want = target.bits();
        if got == want {
            return Ok(iv);
        }
        if got < want {
            if got == 1 || !signedness.is_signed() {
                Ok(self.ir().int_z_extend(iv, target, labels::LL_ZEXT)?)
            } else {
                Ok(self.ir().int_s_extend(iv, target, labels::LL_SEXT)?)
            }
        } else {
            Ok(self.ir().int_truncate(iv, target, labels::LL_TRUNC)?)
        }
    }
}

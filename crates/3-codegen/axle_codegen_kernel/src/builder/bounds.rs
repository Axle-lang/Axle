//! The index guard, and the evidence it produces.
//!
//! Split from [`super::gep`] because it answers a different question and needs
//! none of that module's `unsafe`: `gep` computes addresses, this one
//! *constrains an index* so an address may be computed with an `inbounds`
//! claim. Keeping it here also keeps the `unsafe` exemption where it was — in
//! one audited module — rather than spreading it to a second.

use super::{FnBuilder, IrResult};
use inkwell::values::{BasicMetadataValueEnum, FunctionValue, InstructionValue, IntValue};
use inkwell::IntPredicate;

/// Evidence that an index has been constrained to its allocation.
///
/// `inbounds` is a promise to LLVM, not a description: claim it on an index
/// that can run past the allocation and the optimiser is entitled to fold
/// against the claim — including deleting a bounds check a few instructions
/// later, which turns a clean trap into a wrong read. The obligation was
/// carried by an `unsafe` block and a `// SAFETY:` paragraph naming the guard
/// emitted above it, and nothing tied the two: moving the guard left the
/// paragraph behind, still true-looking.
///
/// So the claim is a value now. [`FnBuilder::guard_index`] mints one by
/// *emitting* the comparison and the branch that make an out-of-range index
/// unreachable — that one cannot be forged. [`InBounds::assume_static`] is the
/// other door, for an index a compile-time bound already settles, and it is
/// named so every unproven claim is one grep and carries its reason at the
/// site.
#[derive(Debug, Clone, Copy)]
pub struct InBounds {
    /// Why the index is in range, for the reader who finds this call.
    reason: &'static str,
}

impl InBounds {
    /// Claim the index is in range on the strength of a bound proven before
    /// emission — a static array's length, a stamped element count.
    ///
    /// The runtime guard is the other constructor and it proves what it
    /// claims; this one asserts. `reason` says on what, and is the whole point
    /// of the constructor being separate: a claim nobody can name is a claim
    /// nobody checked.
    pub fn assume_static(reason: &'static str) -> Self {
        Self { reason }
    }

    /// What the claim rests on.
    pub fn reason(self) -> &'static str {
        self.reason
    }
}

/// What the abort block calls when the index is out of range.
///
/// A function and its arguments rather than a closure, for the reason
/// [`crate::alloc::NullAbort`] takes that shape: the abort is one call and an
/// `unreachable`, and taking it as data keeps this module free of the caller's
/// error type.
pub struct IndexAbort<'ctx, 'a> {
    /// The function the abort block calls.
    pub panic_fn: FunctionValue<'ctx>,
    /// Its arguments — typically the offending index and the length.
    pub args: &'a [BasicMetadataValueEnum<'ctx>],
}

/// The names the emitted guard carries.
pub struct IndexGuardLabels<'a> {
    /// Names the `icmp uge idx, len`.
    pub compare: &'a str,
    /// The block the out-of-range path branches to.
    pub abort_block: &'a str,
    /// The block execution continues in.
    pub ok_block: &'a str,
    /// Names the call inside the abort block.
    pub abort_call: &'a str,
}

impl<'ctx> FnBuilder<'ctx, '_> {
    /// Constrain `idx` to `[0, len)` and hand back the evidence.
    ///
    /// One **unsigned** compare covers both ends: a negative index sign-extended
    /// to the pointer width reads as a huge unsigned value and fails `uge` just
    /// as a too-large positive one does. The out-of-range path ends in
    /// `unreachable`, so on every path a caller can observe the index is in
    /// range — which is exactly what [`InBounds`] then lets it claim to LLVM.
    ///
    /// A condition that folds to a constant false guards nothing: emitting it
    /// costs two blocks, a branch and a call on a path no execution takes, and
    /// splits the block the caller was mid-way through. The evidence is handed
    /// back all the same, because a compare that cannot be true is a proof.
    ///
    /// The builder is left where execution continues. The returned branch is
    /// the caller's to annotate — a branch-weight profile is a decision about
    /// what is hot, which this module has no view on.
    ///
    /// # Errors
    /// [`IrError::Shape`] when the block is already terminated, or the builder
    /// is not inside a function.
    pub fn guard_index(
        &self,
        idx: IntValue<'ctx>,
        len: IntValue<'ctx>,
        labels: IndexGuardLabels<'_>,
        on_out_of_range: IndexAbort<'ctx, '_>,
    ) -> IrResult<(InBounds, Option<InstructionValue<'ctx>>)> {
        let bad = self.int_compare(IntPredicate::UGE, idx, len, labels.compare)?;
        if bad.is_const() && bad.get_zero_extended_constant() == Some(0) {
            return Ok((
                InBounds {
                    reason: "the range compare folded to a constant false",
                },
                None,
            ));
        }
        let function = self.current_function()?;
        let abort_bb = self.append_in(function, labels.abort_block);
        let ok_bb = self.append_in(function, labels.ok_block);
        let br = self.cond_br(bad, abort_bb, ok_bb)?;

        self.position(abort_bb);
        self.call(
            on_out_of_range.panic_fn,
            on_out_of_range.args,
            labels.abort_call,
        )?;
        self.unreachable()?;

        self.position(ok_bb);
        Ok((
            InBounds {
                reason: "a runtime compare made the out-of-range path unreachable",
            },
            Some(br),
        ))
    }
}

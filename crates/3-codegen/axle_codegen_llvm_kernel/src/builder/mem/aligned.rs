//! Loads and stores that state an alignment a front end proved for the address.
//!
//! Between the two memory doors that already exist: [`FnBuilder::load`] claims
//! the type's natural alignment (a promise about the address), and
//! [`FnBuilder::load_unaligned`] claims none. These claim exactly what they are
//! handed, and what they are handed is a [`ProvenAlignment`] — a value only
//! [`ProvenAlignment::claim`] mints, already capped at what any allocator on
//! these targets returns. So the kernel cannot be made to over-claim by a
//! caller that mis-sums a proof, and it states no more than it was told.
//!
//! Entry: a positioned builder and an address the caller proved aligned. Exit:
//! the instruction, carrying the proven alignment and no alias or range
//! metadata — those are separate claims about the bytes, made elsewhere or not
//! at all.

use crate::annotate::attributes::ProvenAlignment;
use crate::builder::refusal::{
    ALIGNED_LOAD_ALIGNMENT_REFUSED, ALIGNED_LOAD_NOT_AN_INSTRUCTION,
    ALIGNED_STORE_ALIGNMENT_REFUSED,
};
use crate::builder::sealed::Wraps;
use crate::builder::types::typed;
use crate::builder::{FnBuilder, Instruction, IrError, IrResult, Pointer, TypedAs, Value};

impl<'ctx, 'a> FnBuilder<'ctx, 'a> {
    /// Load a `pointee_ty` value from `ptr`, stating the alignment `proven`
    /// for it.
    ///
    /// The write half of the pair is [`Self::store_aligned_to`]; the claim-free
    /// form is [`Self::load_unaligned`].
    /// # Errors
    /// [`IrError::Shape`] when the emitted value is not an instruction the
    /// alignment can be set on.
    pub fn load_aligned_to<T: TypedAs<'ctx>>(
        &self,
        pointee_ty: T,
        ptr: Pointer<'ctx>,
        proven: ProvenAlignment,
        name: &str,
    ) -> IrResult<T::Value> {
        let loaded: Value<'ctx> =
            self.emit(|b| b.build_load(pointee_ty.into().llvm(), ptr.llvm(), name))?;
        let inst = loaded
            .instruction()
            .ok_or_else(|| IrError::shape(ALIGNED_LOAD_NOT_AN_INSTRUCTION))?;
        inst.llvm()
            .set_alignment(proven.bytes())
            .map_err(|_| IrError::shape(ALIGNED_LOAD_ALIGNMENT_REFUSED))?;
        typed::at::<T>(loaded)
    }

    /// Store `value` at `ptr`, stating the alignment `proven` for it. See
    /// [`Self::load_aligned_to`].
    /// # Errors
    /// [`IrError::Shape`] when the emitted store refuses the alignment.
    pub fn store_aligned_to(
        &self,
        ptr: Pointer<'ctx>,
        value: impl Into<Value<'ctx>>,
        proven: ProvenAlignment,
    ) -> IrResult<Instruction<'ctx>> {
        let inst: Instruction<'ctx> =
            self.emit(|b| b.build_store(ptr.llvm(), value.into().llvm()))?;
        inst.llvm()
            .set_alignment(proven.bytes())
            .map_err(|_| IrError::shape(ALIGNED_STORE_ALIGNMENT_REFUSED))?;
        Ok(inst)
    }
}

//! The failure transport's own half of a function's return.
//!
//! A signature `read::function::fail_shape` tagged returns `{ i64 tag, T }` —
//! or the bare tag for a callee that answers nothing. Every value return of
//! such a function is built here: the clean exit passes [`FailureTag::Answered`]
//! with the result, the unwind terminator passes [`FailureTag::Left`] with
//! none, and the aggregate is inserted field by field from the return type the
//! declaration chose. One door, so the pair a caller destructures is the pair
//! the signature declares.
//!
//! The trailing `ptr` the same signature takes is the caller-owned **failure
//! record**, `{ ptr payload, class id }`. A tagged frame
//! writes its failure there just before it returns [`FailureTag::Left`], and the
//! site that sees the tag reads it back; the runtime's per-thread slot is not
//! touched on that path.
//!
//! One record serves a whole frame. A tagged frame hands its callees the record
//! it was itself given, so a failure it only forwards is already where its
//! caller will look; a frame with no failure record of its own (the entry point,
//! a coroutine machine, a function the runtime calls) keeps one record and, when
//! a failure leaves it, re-arms the runtime slot for the caller that polls.

use axle_common::abi::EXCEPTION_CLASS_ID_KIND;

use axle_codegen_llvm_kernel::ir::{Addr, Int, Pointer, Value};
use axle_codegen_llvm_kernel::types::{Packing, StructRepr};
use axle_codegen_llvm_kernel::{calls, downcast};

use crate::error::{internal_err, msg, CodegenError};
use crate::hir_codegen::{read, ProgramCodegen};
use crate::labels;

/// What a tagged return's tag says about the frame that wrote it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::hir_codegen) enum FailureTag {
    /// The callee reached a `return`; field 1 holds its result.
    Answered,
    /// A failure left the callee; field 1 is undefined, and the payload is in
    /// the failure record its caller handed it.
    Left,
}

impl FailureTag {
    /// The constant the tag field carries. Non-zero for [`Self::Left`] because
    /// a caller branches on "not zero"; which class left is in the record, not
    /// in the tag.
    fn code(self) -> u64 {
        match self {
            FailureTag::Answered => 0,
            FailureTag::Left => 1,
        }
    }
}

impl<'ctx, 'hir> ProgramCodegen<'ctx, 'hir> {
    /// Whether the function being emitted is one the failure transport tagged.
    pub(in crate::hir_codegen) fn current_fn_takes_failure_slot(&self) -> bool {
        self.current_fn()
            .is_some_and(|f| read::function::takes_failure_slot(self, f))
    }

    /// The failure record **this** function was handed by its own caller, or
    /// `None` when its signature takes none.
    fn given_failure_record(&self) -> Result<Option<Pointer<'ctx>>, CodegenError> {
        let Some(f) = self.current_fn() else {
            return Ok(None);
        };
        if !read::function::takes_failure_slot(self, f) {
            return Ok(None);
        }
        let slot = read::function::abi_params(f).len();
        let param = calls::nth_param(self.current_function()?, slot)
            .map_err(|_| internal_err(msg::TAGGED_RETURN_NOT_A_PAIR))?;
        Ok(Some(downcast::expect_ptr(
            param,
            "the trailing failure record is a pointer",
        )?))
    }

    /// The `{ ptr payload, class id }` layout of a failure record.
    fn failure_record_type(&self) -> StructRepr<'ctx> {
        let types = self.types();
        let class_id = types.int_of(EXCEPTION_CLASS_ID_KIND);
        types.struct_of(&[types.pointer().into(), class_id.into()], Packing::Padded)
    }

    /// The failure record this frame hands its fallible callees and reads
    /// their failures back from.
    ///
    /// A tagged frame answers with the one it was given, so a failure that
    /// passes through it needs no copy. Any other frame owns one slot for the
    /// whole function, allocated on first use so a frame that calls no fallible
    /// function pays no `alloca`.
    pub(in crate::hir_codegen) fn failure_record(&mut self) -> Result<Pointer<'ctx>, CodegenError> {
        if let Some(given) = self.given_failure_record()? {
            return Ok(given);
        }
        if let Some(slot) = self.state.bindings.failure_record_slot {
            return Ok(slot.ptr());
        }
        let record = self.failure_record_type();
        let slot = self.entry_slot(record.into(), labels::LL_FAIL_RECORD)?;
        self.state.bindings.failure_record_slot = Some(slot);
        Ok(slot.ptr())
    }

    /// The address of each field of `record`: the payload, then the class id.
    fn failure_record_fields(
        &mut self,
        record: Pointer<'ctx>,
    ) -> Result<(Addr<'ctx>, Addr<'ctx>), CodegenError> {
        let layout = self.failure_record_type();
        let payload = self
            .ir()
            .struct_gep(layout, record, 0, labels::LL_FAIL_PAYLOAD)?;
        let class_id = self
            .ir()
            .struct_gep(layout, record, 1, labels::LL_FAIL_CLASS)?;
        Ok((payload, class_id))
    }

    /// Write `(payload, class id)` into `record`.
    pub(in crate::hir_codegen) fn write_failure_record(
        &mut self,
        record: Pointer<'ctx>,
        payload: Pointer<'ctx>,
        class_id: Int<'ctx>,
    ) -> Result<(), CodegenError> {
        let (payload_at, class_at) = self.failure_record_fields(record)?;
        self.ir().store_at(payload_at, payload)?;
        self.ir().store_at(class_at, class_id)?;
        Ok(())
    }

    /// Read `(payload, class id)` back out of `record`.
    pub(in crate::hir_codegen) fn read_failure_record(
        &mut self,
        record: Pointer<'ctx>,
    ) -> Result<(Pointer<'ctx>, Int<'ctx>), CodegenError> {
        let (payload_at, class_at) = self.failure_record_fields(record)?;
        let payload = self.ir().load_ptr_at(payload_at, labels::LL_FAIL_PAYLOAD)?;
        let class_id = self.ir().load_int_at(class_at, labels::LL_FAIL_CLASS)?;
        Ok((payload, class_id))
    }

    /// Close the current block with the tagged return: the pair, or the tag
    /// alone when the function answers nothing.
    ///
    /// See [`FailureTag`] for what `tag` claims, and the module doc for why
    /// this is the only place a tagged exit is written.
    pub(in crate::hir_codegen) fn emit_tagged_return(
        &mut self,
        tag: FailureTag,
        value: Option<Value<'ctx>>,
    ) -> Result<(), CodegenError> {
        let ret = self
            .current_function()?
            .repr()
            .returns()
            .ok_or_else(|| internal_err(msg::TAGGED_RETURN_NOT_A_PAIR))?;
        let code: Int<'ctx> = self.ir().const_u64(tag.code());
        let Some(pair) = ret.as_struct() else {
            // `void ! E`: the pair collapses to the tag, which is the return
            // type `carry_failure` chose for it.
            if value.is_some() || ret.as_int().is_none() {
                return Err(internal_err(msg::TAGGED_RETURN_NOT_A_PAIR));
            }
            self.ir().ret(Some(code.into()))?;
            return Ok(());
        };
        let mut agg = self
            .ir()
            .insert_field(pair.undef(), code, 0, labels::LL_FAIL_TAG)?;
        if let Some(v) = value {
            agg = self.ir().insert_field(agg, v, 1, labels::LL_FAIL_VALUE)?;
        }
        self.ir().ret(Some(agg.into()))?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::FailureTag;

    /// A caller branches on the tag being zero, so the clean answer must be zero
    /// and a failure that left the callee must read as non-zero.
    #[test]
    fn test_failure_tag_answered_is_zero_and_left_is_one() {
        assert_eq!(FailureTag::Answered.code(), 0);
        assert_eq!(FailureTag::Left.code(), 1);
    }
}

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
//! The emplacement — the trailing `ptr` the same signature takes — is the
//! caller-owned storage a failure's payload goes to. It is threaded here so a
//! callee can name it; the payload itself still travels in the runtime slot
//! until the sites stop polling for it.

use axle_codegen_kernel::ir::{Int, Pointer, Value};
use axle_codegen_kernel::{calls, downcast};

use crate::error::{internal_err, msg, CodegenError};
use crate::hir_codegen::{read, ProgramCodegen};
use crate::labels;

/// What a tagged return's tag says about the frame that wrote it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::hir_codegen) enum FailureTag {
    /// The callee reached a `return`; field 1 holds its result.
    Answered,
    /// A failure left the callee; field 1 is undefined, and the payload is in
    /// the emplacement its caller handed it.
    Left,
}

impl FailureTag {
    /// The constant the tag field carries. Non-zero for [`Self::Left`] because
    /// a caller branches on "not zero", and a later increment replaces the
    /// single bit with the dense rank of the class that left.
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

    /// The emplacement **this** function was handed by its own caller, or
    /// `None` when its signature takes none. A site forwarding a failure it
    /// cannot keep hands this one on.
    pub(in crate::hir_codegen) fn current_fn_emplacement(
        &self,
    ) -> Result<Option<Pointer<'ctx>>, CodegenError> {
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
            "the trailing failure emplacement is a pointer",
        )?))
    }

    /// The emplacement of last resort: a frame that takes none of its own and
    /// has no `try` slot to hand over still owes the failure an owner, and one
    /// slot per calling function is what it costs.
    pub(in crate::hir_codegen) fn failure_scratch(
        &mut self,
    ) -> Result<Pointer<'ctx>, CodegenError> {
        if let Some(slot) = self.state.bindings.failure_emplacement {
            return Ok(slot.ptr());
        }
        let ty = self.pointer_type();
        let slot = self.entry_slot(ty.into(), labels::LL_FAIL_EMPLACE)?;
        self.state.bindings.failure_emplacement = Some(slot);
        Ok(slot.ptr())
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

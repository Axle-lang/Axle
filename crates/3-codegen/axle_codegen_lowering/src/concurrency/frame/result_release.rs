//! The release pair the runtime takes for a result nobody consumes: a machine
//! creation and every launch door that hands a value to a handle pass it.

use axle_common::abi::{SLOT_DROP_ARRAY, SLOT_DROP_NONE};
use axle_hir_core::verdict::ValueRelease;

use axle_codegen_llvm_kernel::ir::{Int, Pointer};

use super::array_drop;
use crate::alloc::dtor;
use crate::error::CodegenError;
use crate::ProgramCodegen;

/// How the runtime releases a value nobody consumes: the two words a creation
/// and a launch door take side by side.
pub(in super::super) struct ReleaseWords<'ctx> {
    /// The `SLOT_DROP_*` discriminant.
    pub(in super::super) kind: Int<'ctx>,
    /// The class destructor, or the function that releases an array; null when
    /// the kind needs none.
    pub(in super::super) destructor: Pointer<'ctx>,
}

impl<'ctx> ReleaseWords<'ctx> {
    /// The words of `release`; `None` is the kind that releases nothing.
    pub(in super::super) fn of(
        cg: &mut ProgramCodegen<'ctx, '_>,
        release: Option<&ValueRelease>,
    ) -> Result<Self, CodegenError> {
        let (kind, destructor) = match release {
            None => (SLOT_DROP_NONE, cg.pointer_type().const_null()),
            Some(ValueRelease::Slot(kind)) => (
                kind.abi_discriminant(),
                dtor::fn_ptr_or_null(cg, kind.class(), cg.pointer_type())?,
            ),
            Some(ValueRelease::Array(owed)) => (
                SLOT_DROP_ARRAY,
                array_drop::function_for(cg, &owed.release())?.address(),
            ),
        };
        Ok(Self {
            kind: cg.ir().const_i64(kind),
            destructor,
        })
    }
}

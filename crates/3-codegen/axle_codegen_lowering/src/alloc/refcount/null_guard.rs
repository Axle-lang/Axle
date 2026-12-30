//! The `if ptr != null` region every count update runs inside.
//!
//! Entry: a handle and the nullability sema stamped on it. Exit: `None` for a
//! handle proven non-null, else an open region whose skipped edge is the null
//! one, weighted cold. The caller closes it, since the overflow and underflow
//! guards split the guarded path in between.

use axle_hir_core::verdict::PointerNullability;

use axle_codegen_llvm_kernel::ir::Pointer;
use axle_codegen_llvm_kernel::regions::{NullGuard, NullGuardLabels};

use crate::error::CodegenError;
use crate::optimization::branch_weights;
use crate::ProgramCodegen;

/// Open the region for `ptr`: updating the count of a null handle is a no-op.
pub(super) fn open<'ctx>(
    cg: &ProgramCodegen<'ctx, '_>,
    ptr: Pointer<'ctx>,
    nullability: PointerNullability,
    labels: NullGuardLabels<'_>,
) -> Result<Option<NullGuard<'ctx>>, CodegenError> {
    match nullability {
        PointerNullability::MaybeNull => {
            Ok(Some(branch_weights::open_rarely_null(cg, ptr, labels)?))
        }
        PointerNullability::NonNull => Ok(None),
    }
}

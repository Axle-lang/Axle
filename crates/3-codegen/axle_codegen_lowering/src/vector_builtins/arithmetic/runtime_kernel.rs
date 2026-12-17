//! The vector shapes whose fused multiply-add runs in a CPU-dispatched runtime
//! kernel (`axle_runtime::simd_dispatch`) rather than as an inline LLVM
//! intrinsic, on a target compiled without FMA.
//!
//! The set is typed here and must stay equal to
//! `axle_common::limits::SIMD_DISPATCH_SHAPES`, the list the runtime registers
//! its kernels from. A shape listed here and missing there is a link error; the
//! reverse leaves a kernel nothing calls. The test below holds the two lists
//! together.

use axle_hir_core::vector::{VectorElem, VectorShape};

use axle_hir::program::TierFeature;

use crate::{read, ProgramCodegen};

/// A shape the runtime holds a kernel for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::vector_builtins) enum RuntimeKernel {
    F32x4,
    F32x8,
    F64x2,
    F64x4,
}

impl RuntimeKernel {
    const ALL: [Self; 4] = [Self::F32x4, Self::F32x8, Self::F64x2, Self::F64x4];

    /// The kernel serving `shape`, or `None` for a shape LLVM lowers inline.
    pub(in crate::vector_builtins) fn of(shape: VectorShape) -> Option<Self> {
        Self::ALL.into_iter().find(|kernel| kernel.shape() == shape)
    }

    /// The kernel a fused multiply-add on `shape` calls.
    ///
    /// Only when the body is compiled without FMA: with it, `llvm.fma` is one
    /// instruction per vector and the kernel would add a spill of three
    /// operands, an indirect call and a reload for the same single-rounded
    /// answer. A body sema stamped [`TargetTier::X86V3`] or
    /// [`TargetTier::X86V4`] has FMA whatever the build's own level, since only
    /// a host of that level ever enters it.
    ///
    /// [`TargetTier::X86V3`]: axle_hir::program::TargetTier::X86V3
    /// [`TargetTier::X86V4`]: axle_hir::program::TargetTier::X86V4
    pub(in crate::vector_builtins) fn for_fma(
        cg: &ProgramCodegen<'_, '_>,
        shape: VectorShape,
    ) -> Option<Self> {
        let body_has_fma =
            read::function::current_target_tier(cg).may_use(TierFeature::Fma, &cg.opts.simd);
        Self::of(shape).filter(|_| !body_has_fma)
    }

    fn shape(self) -> VectorShape {
        match self {
            Self::F32x4 => VectorShape::new(VectorElem::F32, 4),
            Self::F32x8 => VectorShape::new(VectorElem::F32, 8),
            Self::F64x2 => VectorShape::new(VectorElem::F64, 2),
            Self::F64x4 => VectorShape::new(VectorElem::F64, 4),
        }
    }
}

#[cfg(test)]
mod tests {
    use axle_common::limits::SIMD_DISPATCH_SHAPES;

    use super::*;

    #[test]
    fn test_runtime_kernel_shapes_equal_the_dispatch_list() {
        let typed: Vec<(&str, u32)> = RuntimeKernel::ALL
            .iter()
            .map(|kernel| {
                let shape = kernel.shape();
                (shape.elem.name(), shape.lanes)
            })
            .collect();
        assert_eq!(typed, SIMD_DISPATCH_SHAPES);
    }

    #[test]
    fn test_runtime_kernel_of_an_undispatched_shape_is_none() {
        assert_eq!(
            RuntimeKernel::of(VectorShape::new(VectorElem::F32, 2)),
            None
        );
        assert_eq!(
            RuntimeKernel::of(VectorShape::new(VectorElem::F64, 8)),
            None
        );
        assert_eq!(
            RuntimeKernel::of(VectorShape::new(VectorElem::I32, 4)),
            None
        );
    }
}

//! The runtime's vector math kernels in a user module: folded in where a call
//! names one, inlined once the loop passes have run, and swept.
//!
//! A kernel has no caller until the loop vectoriser widens a scalar call into
//! one, deep inside the level's pipeline. Three things follow, and they are
//! this file:
//!
//! - the body must be in the module, and referenced by nothing, *through* the
//!   pipeline: it is held as an external definition, which no pass discards;
//! - the inliner has already run when the call appears, so an inlining step
//!   follows the pipeline, with the cleanup the folded body needs;
//! - what is left is narrowed to `internal` and swept, so no kernel reaches the
//!   object as a symbol two units could both define.
//!
//! Entry: a module whose lowered calls may name kernels (declarations only).
//! Exit of [`Compiler::fold_vector_kernels`]: each named kernel is defined.
//! Exit of [`Compiler::settle_vector_kernels`]: no kernel call is left, and no
//! kernel body nothing reaches.

use std::borrow::Cow;

use axle_common::target::Target;
use axle_hir_core::tables::vector_math::VectorMath;

use axle_codegen_llvm_kernel::annotate::{self, AttrKind, FnAttrPlan};
use axle_codegen_llvm_kernel::ir::{Context, Function};
use axle_codegen_llvm_kernel::machine::{self, Machine, PassPipeline};
use axle_codegen_llvm_kernel::module::{Linkage, Module};
use axle_codegen_lowering::error::{llvm_err_vec as codegen_err_vec, CodegenError};
use axle_codegen_lowering::VectorKernels;

use super::pipeline::module_link_error;
use super::{Compiler, NativeLeaves};

/// Inline the kernels into the loops that call them, then fold the constants
/// and straighten the branches the inlined bodies bring.
const INLINE_KERNELS_TAIL: &str = concat!(
    "always-inline,function(",
    machine::cleanup_function_passes!(),
    ")"
);

/// Drop the kernel bodies nothing calls once they are inlined.
const SWEEP_KERNELS: &str = "globaldce";

impl Compiler {
    /// Whether this build folds the native leaves into the module it compiles.
    ///
    /// Four conditions, all needed: the optimiser runs (nothing inlines a leaf
    /// below it), the target is the host (the native IR carries the host
    /// datalayout and triple), allocations are not counted (an allocation
    /// inside an inlined leaf is invisible to the redirect, its release is
    /// not), and the caller did not ask for the leaves out of line.
    pub(super) fn folds_native_leaves(&self) -> bool {
        self.opt_level.runs_optimiser()
            && self.effective_target() == Target::host()
            && !self.alloc_stats()
            && self.native_leaves != NativeLeaves::OutOfLine
    }

    /// Whether a module compiled now may name the kernels.
    ///
    /// `Folded` exactly where [`Self::fold_vector_kernels`] will define them:
    /// a kernel named and not folded would be a call into the runtime archive,
    /// whose single object the folded runtime bitcode already defines.
    pub(super) fn vector_kernels(&self) -> VectorKernels {
        let folded = self.folds_native_leaves() && !self.vector_kernel_ir.is_empty();
        match folded {
            true => VectorKernels::Folded,
            false => VectorKernels::Absent,
        }
    }

    /// Define the kernels `module` names, held so the pipeline keeps them.
    pub(super) fn fold_vector_kernels<'ctx>(
        &self,
        module: &Module<'ctx>,
        context: &'ctx Context,
    ) -> Result<(), Vec<CodegenError>> {
        if self.vector_kernels() == VectorKernels::Absent || named_kernels(module).is_empty() {
            return Ok(());
        }
        self.vector_kernel_ir
            .fold_into_internal(module, context)
            .map_err(|e| codegen_err_vec(module_link_error(e.leaf_name, e.source)))?;
        let inlined = FnAttrPlan {
            fn_attrs: vec![AttrKind::Alwaysinline],
            ..Default::default()
        };
        for kernel in defined_kernels(module) {
            annotate::apply_fn_plan(context.types(), kernel, &inlined)
                .map_err(|e| vec![CodegenError::from(e)])?;
        }
        self.hold_vector_kernels(module);
        Ok(())
    }

    /// Make the kernels `module` defines external, which is what keeps a body
    /// nothing calls yet through `globaldce` and the pipeline.
    ///
    /// Asked again after the post-link internalisation, which narrows every
    /// definition the program does not export.
    pub(super) fn hold_vector_kernels(&self, module: &Module<'_>) {
        for kernel in defined_kernels(module) {
            kernel.set_linkage(Linkage::External);
        }
    }

    /// The level's pipeline for `module`, with the kernel inlining step when
    /// the module holds kernels.
    pub(super) fn tail_with_vector_kernels<'m>(
        &self,
        module: &Module<'_>,
        tail: Option<&'m str>,
    ) -> Option<Cow<'m, str>> {
        if defined_kernels(module).is_empty() {
            return tail.map(Cow::Borrowed);
        }
        Some(match tail {
            Some(tail) => Cow::Owned(format!("{tail},{INLINE_KERNELS_TAIL}")),
            None => Cow::Borrowed(INLINE_KERNELS_TAIL),
        })
    }

    /// Narrow the kernels the pipeline left and drop the ones nothing calls.
    pub(super) fn settle_vector_kernels(
        &self,
        module: &Module<'_>,
        machine: &Machine,
    ) -> Result<(), Vec<CodegenError>> {
        let kernels = defined_kernels(module);
        if kernels.is_empty() {
            return Ok(());
        }
        for kernel in kernels {
            kernel.set_linkage(Linkage::Internal);
        }
        machine::run_pipeline(module, machine, PassPipeline::plain(SWEEP_KERNELS))
            .map_err(|e| vec![CodegenError::from(e)])
    }
}

/// The kernels `module` declares or defines.
fn named_kernels<'ctx>(module: &Module<'ctx>) -> Vec<Function<'ctx>> {
    VectorMath::kernel_symbols()
        .filter_map(|symbol| module.function(&symbol))
        .collect()
}

/// The kernels `module` holds a body for.
fn defined_kernels<'ctx>(module: &Module<'ctx>) -> Vec<Function<'ctx>> {
    named_kernels(module)
        .into_iter()
        .filter(|kernel| kernel.block_count() > 0)
        .collect()
}

#[cfg(test)]
mod tests {
    use axle_codegen_lowering::OptLevel;

    use super::*;
    use crate::compiler::AllocStats;

    const PROBE_KERNEL: &str = "axle_vk_probe";
    const PROBE_IR: &[u8] = b"define void @axle_vk_probe() { ret void }";

    /// Without a registered kernel leaf no call can name a kernel, so the module
    /// is told the kernels are absent whatever the level is.
    #[test]
    fn test_vector_kernels_absent_without_a_registered_leaf() {
        let compiler = Compiler::new("p").with_opt_level(OptLevel::O3);
        assert!(matches!(compiler.vector_kernels(), VectorKernels::Absent));
    }

    /// At `-O2` on the host with a leaf registered, the module is told the
    /// kernels are folded in: the flag and `fold_vector_kernels` must agree, or
    /// a named kernel would be a call into the runtime archive.
    #[test]
    fn test_vector_kernels_folded_at_o2_on_the_host_with_a_leaf() {
        let compiler = Compiler::new("p")
            .with_opt_level(OptLevel::O2)
            .with_vector_kernel_leaves(&[(PROBE_KERNEL, PROBE_IR)]);
        assert!(matches!(compiler.vector_kernels(), VectorKernels::Folded));
    }

    /// Both gates must hold: below `-O2` no pipeline inlines the kernel, and
    /// under allocation counting the leaves stay out of line so every allocation
    /// is seen by the redirect. Dropping either gate would fold the kernels into
    /// a build that cannot use them or that the counter cannot see into.
    #[test]
    fn test_vector_kernels_absent_below_o2_or_under_allocation_counting() {
        let below = Compiler::new("p")
            .with_opt_level(OptLevel::O1)
            .with_vector_kernel_leaves(&[(PROBE_KERNEL, PROBE_IR)]);
        assert!(matches!(below.vector_kernels(), VectorKernels::Absent));

        let counted = Compiler::new("p")
            .with_opt_level(OptLevel::O2)
            .with_alloc_stats(AllocStats::On)
            .with_vector_kernel_leaves(&[(PROBE_KERNEL, PROBE_IR)]);
        assert!(matches!(counted.vector_kernels(), VectorKernels::Absent));
    }

    /// With the leaves asked out of line the fold step returns before it
    /// reaches the kernels, so the module must not be told they are folded.
    #[test]
    fn test_vector_kernels_absent_when_the_leaves_stay_out_of_line() {
        let compiler = Compiler::new("p")
            .with_opt_level(OptLevel::O2)
            .with_native_leaves(NativeLeaves::OutOfLine)
            .with_vector_kernel_leaves(&[(PROBE_KERNEL, PROBE_IR)]);
        assert!(matches!(compiler.vector_kernels(), VectorKernels::Absent));
    }
}

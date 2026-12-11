//! Folding code the program did not write into its module: the stdlib and
//! runtime bitcode blobs, then the native hot leaves.
//!
//! Entry: a module holding the program's own lowered bodies. Exit: the same
//! module with every blob body it reaches, laid out as a whole fold lays them
//! out, and — on a host target at `-O ≥ 2` — the native leaves folded in
//! behind them for the inliner.
//!
//! The two folds are one step because their order is part of the result: the
//! blob symbols can be laid out only once the leaves are in.

use std::collections::HashSet;

use axle_codegen_llvm_kernel::ir::Context;
use axle_codegen_llvm_kernel::module::{self, Module};

use super::pipeline::module_link_error;
use super::{Compiler, NativeLeaves};
use axle_common::target::Target;

use axle_codegen_lowering::error::{llvm_err_vec as codegen_err_vec, CodegenError};
use axle_codegen_lowering::runtime_attrs;

/// Buffer label of the `extra_bitcodes` blobs in a fold diagnostic; the whole
/// fold suffixes each blob's index.
const EXTRA_BITCODE_LABEL: &str = "extra-bitcode";

impl Compiler {
    /// Fold the `extra_bitcodes` blobs, then the native leaves, into `module`,
    /// keeping every `visible` symbol a blob defines.
    pub(super) fn fold_foreign_code<'ctx>(
        &self,
        module: &Module<'ctx>,
        context: &'ctx Context,
        visible: &HashSet<String>,
    ) -> Result<(), Vec<CodegenError>> {
        let fold = self.link_extra_bitcodes(module, context, visible)?;
        self.import_native_ir(module, context)?;
        runtime_attrs::restamp_folded(context.types(), module).map_err(|e| vec![e])?;
        // The leaves must be in before the blob symbols are laid out where a
        // whole fold puts them.
        if let Some(fold) = fold {
            fold.finish()
                .map_err(|e| codegen_err_vec(module_link_error(EXTRA_BITCODE_LABEL, e)))?;
        }
        Ok(())
    }

    /// Fold the native hot leaves (`axle_shared_free`, …) into `module` so
    /// LLVM inlines them instead of calling across the opaque
    /// `libaxle_runtime.a` boundary: `available_externally` for the inlinable
    /// ones, `linkonce_odr` for the out-of-line ones. The real definitions stay
    /// in the staticlib, so no competing symbol is emitted and a non-inlined
    /// call still resolves.
    ///
    /// Gated to `-O ≥ 2` (`runs_optimiser`) on a **host** target: the fold pays
    /// only under the `default<O…>` pipeline that inlines and hoists these
    /// leaves, and the native IR carries the host datalayout and triple, which
    /// a cross-target module would contradict. A cross, `-O0` or `-O1` build
    /// keeps the calls out-of-line: a perf difference, never a correctness one.
    ///
    /// The rustc-baked `target-cpu` / `target-features` attributes are
    /// stripped: an empty feature set is a subset of every caller's, and LLVM
    /// refuses to inline a callee whose features the caller lacks.
    fn import_native_ir<'ctx>(
        &self,
        module: &Module<'ctx>,
        context: &'ctx Context,
    ) -> Result<(), Vec<CodegenError>> {
        // Allocation counting needs the leaves out of line: an allocation inside
        // an inlined leaf is invisible to the redirect, its release is not.
        if !self.opt_level.runs_optimiser()
            || self.effective_target() != Target::host()
            || self.alloc_stats()
            || self.native_leaves == NativeLeaves::OutOfLine
        {
            return Ok(());
        }
        if !self.native_ir.is_empty() {
            self.native_ir
                .fold_into(module, context)
                .map_err(|e| codegen_err_vec(module_link_error(e.leaf_name, e.source)))?;
        }
        // Out-of-line leaves (`linkonce_odr`): a real in-module symbol LICM can
        // hoist the call to, never inlined into the caller (see `linkonce_ir`).
        if !self.linkonce_ir.is_empty() {
            self.linkonce_ir
                .fold_into_linkonce(module, context)
                .map_err(|e| codegen_err_vec(module_link_error(e.leaf_name, e.source)))?;
        }
        self.fold_vector_kernels(module, context)
    }

    /// Fold the `extra_bitcodes` blobs into `module` so passes see stdlib and
    /// runtime bodies (cross-module inlining, IPO) and lld finds every
    /// Axle-defined non-`extern "C"` fn at link time.
    ///
    /// By need: only the bodies `module` reaches — and the `visible` symbols
    /// the unit must keep whatever reaches them — are read out of the blobs,
    /// which is everything `internalize_post_link` + `globaldce` would leave of
    /// a whole fold. The returned fold is finished once the native leaves are
    /// in.
    ///
    /// A blob holding a symbol shape the fold by need could keep
    /// differently is folded whole, and there is nothing to finish.
    fn link_extra_bitcodes<'m, 'ctx>(
        &self,
        module: &'m Module<'ctx>,
        context: &'ctx Context,
        visible: &HashSet<String>,
    ) -> Result<Option<module::NeededFold<'m, 'ctx>>, Vec<CodegenError>> {
        let mut keep: Vec<&str> = visible.iter().map(String::as_str).collect();
        keep.sort_unstable();
        let fold = module::link_bitcodes_by_need(module, &self.extra_bitcodes, &keep)
            .map_err(|e| codegen_err_vec(module_link_error(EXTRA_BITCODE_LABEL, e)))?;
        if fold.is_some() {
            return Ok(fold);
        }
        for (idx, bc) in self.extra_bitcodes.iter().enumerate() {
            let name = format!("{EXTRA_BITCODE_LABEL}-{idx}");
            module::link_bitcode_module(module, context, bc, &name)
                .map_err(|e| codegen_err_vec(module_link_error(&name, e)))?;
        }
        Ok(None)
    }
}

//! Folding code the program did not write into its module: the stdlib and
//! runtime bitcode blobs, then the native hot leaves.
//!
//! Entry: a module holding the program's own lowered bodies. Exit: the same
//! module with every blob body it reaches, laid out as a whole fold lays them
//! out, and — on a host
//! target at `-O ≥ 2` — the native leaves folded in behind them for the inliner.
//!
//! The two folds are one step because their order is part of the result: the
//! blob symbols can be laid out only once the leaves are in.

use std::collections::HashSet;

use axle_codegen_kernel::ir::Context;
use axle_codegen_kernel::module::{self, Module};

use super::pipeline::module_link_error;
use super::Compiler;
use crate::error::{llvm_err_vec as codegen_err_vec, CodegenError};
use crate::hir_codegen::optimization::runtime_attrs;
use crate::TargetSpec;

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
        // Only now, with the leaves folded in behind the blobs, can the blob
        // symbols be laid out where a whole fold puts them.
        if let Some(fold) = fold {
            fold.finish()
                .map_err(|e| codegen_err_vec(module_link_error(EXTRA_BITCODE_LABEL, e)))?;
        }
        Ok(())
    }

    /// Fold every `native_ir` blob into `module` as `available_externally`,
    /// so LLVM **inlines** these native hot leaves (`axle_shared_free`, …) at
    /// the call site instead of calling across the opaque `libaxle_runtime.a`
    /// boundary. The real definitions stay in the staticlib, so
    /// `available_externally` emits no competing symbol and any non-inlined
    /// call still resolves.
    ///
    /// Gated to `-O ≥ 2` on a **host** target, for the shape it assumes rather
    /// than for any pass: the fold pays only under the machine `default<O…>`
    /// pipeline that inlines and hoists these leaves, and the native IR carries
    /// the host datalayout/triple (`build.rs` builds it for the host `TARGET`),
    /// so a cross-target user module would mismatch. A cross or `-O0` / `-O1`
    /// build keeps the calls out-of-line — a perf difference, never a
    /// correctness one.
    ///
    /// Each imported definition is set to `available_externally` and has its
    /// rustc-baked `target-cpu` / `target-features` string attributes
    /// stripped: an empty feature set is a subset of every caller's, so the
    /// leaf inlines regardless of the user function's host-CPU tuning (LLVM
    /// refuses to inline a callee whose target-features the caller lacks).
    fn import_native_ir<'ctx>(
        &self,
        module: &Module<'ctx>,
        context: &'ctx Context,
    ) -> Result<(), Vec<CodegenError>> {
        // The machine pipeline folds and hoists these leaves, and the IR
        // carries the host layout. A measured build keeps them out of line: an
        // allocation made inside an inlined leaf is a call the counting
        // redirect never sees, while its release from compiled code is counted.
        if !self.opt_level.runs_optimiser()
            || self.effective_target() != TargetSpec::host()
            || self.alloc_stats()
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
        Ok(())
    }

    /// Fold every `extra_bitcodes` blob into `module` so passes see
    /// stdlib / runtime bodies (cross-module inlining, IPO) and lld
    /// finds every Axle-defined non-extern "C" fn at link time.
    ///
    /// By need: only the bodies `module` reaches — and the `visible` symbols
    /// the unit must keep whatever reaches them — are read out of the blobs,
    /// which is everything `internalize_post_link` + `globaldce` would leave of
    /// a whole fold. The returned fold is finished once the native leaves are
    /// in. A blob holding a symbol shape the fold by need could keep
    /// differently is folded whole instead, and there is nothing to finish.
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

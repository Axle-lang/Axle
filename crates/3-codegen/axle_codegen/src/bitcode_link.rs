//! Bitcode-level linking helpers — bridge between user codegen and
//! the prebuilt stdlib bitcode shipped by `axle_stdlib/build.rs`.
//!
//! Bitcode-level merging is distinct from `binary/linker.rs`, which
//! drives `lld` to link object files into an executable. This module
//! operates entirely on in-memory `inkwell::module::Module` blobs.
//!
//! Two flows :
//!
//! * [`Compiler::link_with_stdlib`] — a test-only helper: it compiles a
//!   user `HirProgram` to a fresh LLVM module and links the embedded
//!   stdlib bitcode into it, but deliberately skips the layout pin, the
//!   dead-external prune, and `internalize_post_link`. The production
//!   path is `Compiler::with_extra_bitcode` folded inside
//!   `prepare_user_module`, not this helper.
//! * [`Compiler::merge_bitcodes`] — N already-built bitcode blobs
//!   are linked into one accumulator. Used by the stdlib build
//!   pipeline to merge per-module `.bc` artefacts into
//!   `stdlib.bc`.
//!
//! Both paths run [`Compiler::run_passes`] on the linked module
//! so cross-module inlining / IPO fire on the unified output (a
//! no-op below `-O2`, where there is no pass pipeline to run).
//!
//! Both paths deliberately diverge from
//! [`Compiler::prepare_user_module`] (the user-facing emit pipeline):
//! they do **not** pin the data layout, prune dead externals, or
//! `internalize_post_link`. That asymmetry is intentional, not an
//! oversight — these are stdlib-build helpers, not a final user
//! binary. The stdlib build must keep every body `External` (the
//! whole point of shipping the blob is that user compiles later
//! resolve those symbols) and must not pin a layout onto a relocatable
//! intermediate. Each blob is verified by `compile_hir_to_bitcode`
//! before it is folded, so the linked output starts from valid IR.

use crate::units::UnitPlan;
use inkwell::context::Context;

use crate::compiler::{module_link_error, Compiler};
use crate::error::{llvm_err_vec as codegen_err_vec, CodegenError};

/// Buffer label for the embedded stdlib blob folded by [`Compiler::link_with_stdlib`].
const STDLIB_BLOB_LABEL: &str = "stdlib.bc";
/// Buffer-label prefix for the Nth input of [`Compiler::merge_bitcodes`].
const MERGE_INPUT_PREFIX: &str = "merge-input";

impl Compiler {
    /// Compile `user_hir` to a fresh LLVM module, then link the
    /// stdlib bitcode in. Returns the merged module's bitcode bytes.
    ///
    /// Runs the IR-pass pipeline on the linked module so the user
    /// sees consistent optimisation across every entry point.
    pub fn link_with_stdlib(
        &self,
        user_hir: &axle_hir::HirProgram,
        stdlib_bitcode: &[u8],
    ) -> Result<Vec<u8>, Vec<CodegenError>> {
        let context = Context::create();
        let user_module = self.compile_module(user_hir, &context, &UnitPlan::whole_program())?;

        axle_codegen_kernel::link_bitcode_module(
            &user_module,
            &context,
            stdlib_bitcode,
            STDLIB_BLOB_LABEL,
        )
        .map_err(|e| codegen_err_vec(module_link_error(STDLIB_BLOB_LABEL, e)))?;

        // Run the IR pass pipeline AFTER linking so cross-module
        // inlining / inter-procedural opts can fire on the unified
        // module. At -O0 `pass_target_machine` returns `None` and
        // `run_passes` runs the neutral canonicalization spec against a
        // generic machine; at -O ≥ 1 it runs the full `default<O…>`
        // pipeline on the host-tuned machine.
        self.run_passes(&user_module, self.pass_target_machine()?.as_ref())?;
        Ok(user_module.write_bitcode_to_memory().as_slice().to_vec())
    }

    /// Merge N precompiled bitcode blobs into one.
    ///
    /// Same opt-pipeline policy as [`Self::link_with_stdlib`]: each
    /// input was already passed through `run_passes` at the time
    /// it was emitted, but inter-module simplifications can still
    /// fire after linking. Running the pipeline once over the
    /// accumulator makes the merge output consistent with the
    /// single-module path.
    pub fn merge_bitcodes(&self, bitcodes: &[&[u8]]) -> Result<Vec<u8>, Vec<CodegenError>> {
        let context = Context::create();
        let accumulator = context.create_module(&self.module_name);

        for (idx, bc) in bitcodes.iter().enumerate() {
            let name = format!("{MERGE_INPUT_PREFIX}-{idx}");
            axle_codegen_kernel::link_bitcode_module(&accumulator, &context, bc, &name)
                .map_err(|e| codegen_err_vec(module_link_error(&name, e)))?;
        }

        self.run_passes(&accumulator, self.pass_target_machine()?.as_ref())?;

        Ok(accumulator.write_bitcode_to_memory().as_slice().to_vec())
    }
}

/// Strip inkwell's trailing nul terminator from bitcode bytes destined for a
/// **file read by a strict external tool** (`llvm-dis`, `clang -flto`, the
/// LTO plugin).
///
/// `Module::write_bitcode_to_memory().as_slice()` returns the bitcode stream
/// **plus one** trailing nul byte — the byte layout inkwell's own
/// `create_from_memory_range` expects back (it strips the nul via `len - 1`).
/// That in-memory round-trip must keep the nul, but a bitcode *file* must be
/// exactly the stream: a bitcode stream is a whole number of 32-bit words, so
/// the stray odd byte trips strict readers with "Invalid bitcode signature" /
/// "not a multiple of 4 bytes". Rounding the length down to the word boundary
/// drops the terminator (never a real byte, since the true length is already
/// word-aligned).
pub fn bitcode_bytes_for_file(bytes: &[u8]) -> &[u8] {
    &bytes[..bytes.len() & !3]
}

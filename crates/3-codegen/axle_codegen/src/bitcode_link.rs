//! Bitcode-level linking helpers — bridge between user codegen and
//! the prebuilt stdlib bitcode shipped by `axle_stdlib/build.rs`.
//!
//! Bitcode-level merging is distinct from `crates/3-codegen/axle_link/src/linker.rs`, which
//! drives `lld` to link object files into an executable. This module
//! operates entirely on in-memory [`Module`](axle_codegen_llvm_kernel::module::Module)
//! blobs.
//!
//! Two flows:
//!
//! * [`Compiler::link_with_stdlib`] — compile a user `HirProgram` to a fresh
//!   module and fold a stdlib bitcode blob into it, returning the merged
//!   bitcode. It is the entry the stdlib crate and the tests drive; the compile
//!   path folds through [`Compiler::with_extra_bitcode`] inside
//!   [`prepare_user_module`](Compiler::prepare_user_module) instead.
//! * [`Compiler::merge_bitcodes`] — N built blobs linked into one
//!   accumulator, used by the stdlib build to merge per-module `.bc`
//!   artefacts into `stdlib.bc`.
//!
//! Both run [`Compiler::run_passes`] on the linked module so cross-module
//! inlining and IPO fire on the unified output (a no-op below `-O2`).
//!
//! Neither pins the data layout, prunes dead externals, nor
//! `internalize_post_link`s, which is where they diverge from
//! [`Compiler::prepare_user_module`]: a stdlib build must keep every body
//! `External` — user compiles resolve those symbols later, which is the
//! point of shipping the blob — and must not pin a layout onto a
//! relocatable intermediate.
//!
//! Each blob is verified by
//! [`compile_hir_to_bitcode`](Compiler::compile_hir_to_bitcode) before folding,
//! so the output starts from valid IR.

use axle_codegen_lowering::error::{llvm_err_vec as codegen_err_vec, CodegenError};
use axle_codegen_lowering::labels;
use axle_codegen_lowering::units::UnitPlan;

use axle_codegen_llvm_kernel::ir::Context;
use axle_codegen_llvm_kernel::module;

use crate::compiler::{module_link_error, Compiler};

/// Buffer label for the embedded stdlib blob folded by [`Compiler::link_with_stdlib`].
const STDLIB_BLOB_LABEL: &str = "stdlib.bc";
/// Buffer-label prefix for the Nth input of [`Compiler::merge_bitcodes`].
const MERGE_INPUT_PREFIX: &str = "merge-input";
/// Buffer label for [`Compiler::merge_bitcodes`]'s merged output, refolded in
/// creation order.
const MERGE_OUTPUT_LABEL: &str = "merge-output";

impl Compiler {
    /// Compile `user_hir` to a fresh LLVM module, then link the
    /// stdlib bitcode in. Returns the merged module's bitcode bytes.
    ///
    /// Runs the IR-pass pipeline on the linked module so the user
    /// sees consistent optimisation across every entry point.
    pub fn link_with_stdlib(
        &self,
        user_hir: &axle_hir::program::HirProgram,
        stdlib_bitcode: &[u8],
    ) -> Result<Vec<u8>, Vec<CodegenError>> {
        let context = Context::new();
        let user_module = self.compile_module(user_hir, &context, &UnitPlan::whole_program())?;

        module::link_bitcode_module(&user_module, &context, stdlib_bitcode, STDLIB_BLOB_LABEL)
            .map_err(|e| codegen_err_vec(module_link_error(STDLIB_BLOB_LABEL, e)))?;

        // Run the IR pass pipeline AFTER linking so cross-module inlining /
        // inter-procedural opts fire on the unified module. At -O0
        // `pass_target_machine` returns `None` and the neutral canonicalization
        // spec runs; at -O ≥ 2 the full `default<O…>` pipeline runs.
        self.run_passes(&user_module, self.pass_target_machine()?.as_ref())?;
        Ok(user_module.bitcode())
    }

    /// Merge N precompiled bitcode blobs into one.
    ///
    /// Same opt-pipeline policy as [`Self::link_with_stdlib`]: each input was
    /// already passed through `run_passes` at the time it was emitted, but
    /// inter-module simplifications can still fire after linking.
    ///
    /// Running the pipeline once over the accumulator makes the merge output
    /// consistent with the single-module path.
    pub fn merge_bitcodes(&self, bitcodes: &[&[u8]]) -> Result<Vec<u8>, Vec<CodegenError>> {
        let context = Context::new();
        let accumulator = context.open_module(&self.module_name);

        for (idx, bc) in bitcodes.iter().enumerate() {
            let name = format!("{MERGE_INPUT_PREFIX}-{idx}");
            module::link_bitcode_module(&accumulator, &context, bc, &name)
                .map_err(|e| codegen_err_vec(module_link_error(&name, e)))?;
        }

        self.run_passes(&accumulator, self.pass_target_machine()?.as_ref())?;
        accumulator.rename_producer(labels::LL_IDENT_PRODUCER);

        // Written in the order a whole fold creates its symbols, which is what
        // lets a user compile fold the blob by need and still lay it out as the
        // whole fold would (`module::link_bitcodes_by_need`).
        module::bitcode_in_creation_order(&context, &self.module_name, &accumulator.bitcode())
            .map_err(|e| codegen_err_vec(module_link_error(MERGE_OUTPUT_LABEL, e)))
    }
}

/// Width in bytes of the unit a bitcode stream is a whole number of.
const BITCODE_WORD_BYTES: usize = 4;

/// Strip the trailing nul terminator from bitcode bytes destined for a
/// **file read by a strict external tool** (`llvm-dis`, `clang -flto`, the
/// LTO plugin).
///
/// [`Module::bitcode`](axle_codegen_llvm_kernel::module::Module::bitcode) answers
/// the bitcode stream **plus one** trailing nul byte — the byte layout the
/// kernel's own bitcode reader expects back, and strips again.
///
/// That in-memory round-trip must keep the nul, but a bitcode *file* must be
/// exactly the stream: a bitcode stream is a whole number of 32-bit words, so
/// the stray odd byte trips strict readers with "Invalid bitcode signature" /
/// "not a multiple of 4 bytes". Rounding the length down to the word boundary
/// drops the terminator (never a real byte, since the true length is already
/// word-aligned).
pub fn bitcode_bytes_for_file(bytes: &[u8]) -> &[u8] {
    let whole_words = bytes.len() - bytes.len() % BITCODE_WORD_BYTES;
    &bytes[..whole_words]
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The shape the kernel actually hands over: a whole number of words plus
    /// the terminator. Exactly the terminator comes off.
    #[test]
    fn test_bitcode_bytes_for_file_drops_only_the_terminator() {
        let stream = [1u8, 2, 3, 4, 5, 6, 7, 8];
        let mut with_nul = stream.to_vec();
        with_nul.push(0);
        assert_eq!(bitcode_bytes_for_file(&with_nul), &stream);
    }

    /// Idempotent, which is the property that makes a double application
    /// harmless: run on an already-word-aligned stream it must return every
    /// byte, or a second call anywhere on the write path would eat a real word.
    #[test]
    fn test_bitcode_bytes_for_file_keeps_an_aligned_stream_whole() {
        let aligned = [9u8; 12];
        assert_eq!(bitcode_bytes_for_file(&aligned), &aligned);
        assert_eq!(
            bitcode_bytes_for_file(bitcode_bytes_for_file(&aligned)),
            &aligned
        );
    }

    /// A blob too short to hold one word answers empty rather than panicking.
    /// The failure this guards is a build that produced no bitcode at all:
    /// writing an empty file lets the linker say so, where an index panic
    /// would report the compiler crashing instead.
    #[test]
    fn test_bitcode_bytes_for_file_sub_word_input_is_empty_not_a_panic() {
        for len in 0..4usize {
            assert!(bitcode_bytes_for_file(&vec![7u8; len]).is_empty());
        }
    }

    /// A stream already a whole number of words keeps its last word: the
    /// round-down removes a terminator only when one is there, so a stream of
    /// exactly one word must come back whole.
    #[test]
    fn test_bitcode_bytes_for_file_keeps_the_last_word_of_an_aligned_stream() {
        let one_word = [1u8, 2, 3, 4];
        assert_eq!(bitcode_bytes_for_file(&one_word), &one_word[..]);
    }

    /// A stream with a terminator after a whole word is cut back to that word,
    /// not padded or left alone: five bytes answer the first four.
    #[test]
    fn test_bitcode_bytes_for_file_drops_one_trailing_byte_past_a_word() {
        let with_terminator = [1u8, 2, 3, 4, 0];
        assert_eq!(
            bitcode_bytes_for_file(&with_terminator),
            &[1u8, 2, 3, 4][..]
        );
    }
}

//! The [`Compiler`] entry points: HIR → IR text / binary / bitcode /
//! assembly / object. Each lowers through the shared
//! `prepare_user_module` pipeline (except the bitcode path, which
//! produces the blobs user compiles later link against) and emits via
//! `crate::binary`.

use super::Compiler;
use crate::binary::{module_to_binary_with_cpu, TargetCpu};
use crate::error::llvm_err_vec as codegen_err_vec;
use crate::error::CodegenError;
use crate::target::TargetSpec;
use axle_common::{timed, Profiler};
use inkwell::context::Context;
use inkwell::targets::{FileType, RelocMode};
use std::path::Path;

impl Compiler {
    /// Compile a [`HirProgram`](axle_hir::HirProgram) to LLVM IR text.
    /// Folds in every `extra_bitcodes` blob BEFORE optimisation so the
    /// IR matches what `compile_hir_to_binary` actually feeds the
    /// backend.
    pub fn compile_hir_to_ir_str(
        &self,
        hir: &axle_hir::HirProgram,
    ) -> Result<String, Vec<CodegenError>> {
        let context = Context::create();
        let module = self.prepare_user_module(hir, &context)?;
        self.run_passes(&module, self.pass_target_machine()?.as_ref())?;
        Ok(module.print_to_string().to_string())
    }

    /// Compile a [`HirProgram`](axle_hir::HirProgram) to LLVM IR text
    /// **as this crate emits it** — before `run_passes` touches it.
    ///
    /// [`compile_hir_to_ir_str`](Self::compile_hir_to_ir_str) prints the module
    /// *after* the pass pipeline, which below `-O2` is already
    /// `always-inline,mem2reg,sroa,early-cse,simplifycfg`
    /// ([`OptLevel::pass_pipeline_spec`](crate::config::OptLevel::pass_pipeline_spec)).
    /// So the only IR previously observable had already had its allocas
    /// promoted, its trivial callees folded and its control flow simplified —
    /// which is exactly the work that hides how good the emitted module was to
    /// begin with.
    ///
    /// This is the artefact to measure when the goal is the quality of what
    /// Axle hands LLVM rather than the quality of what LLVM makes of it: a
    /// redundant instruction pair visible here and absent there was cleaned up
    /// by the optimiser, not avoided by the compiler.
    ///
    /// `extra_bitcodes` are still folded in, so the module is the same one the
    /// pipeline would have optimised — only unoptimised.
    pub fn compile_hir_to_ir_str_raw(
        &self,
        hir: &axle_hir::HirProgram,
    ) -> Result<String, Vec<CodegenError>> {
        let context = Context::create();
        let module = self.prepare_user_module(hir, &context)?;
        Ok(module.print_to_string().to_string())
    }

    /// Compile a [`HirProgram`](axle_hir::HirProgram) directly to a
    /// native binary.
    ///
    /// At `-O ≥ 1` the host-tuned target machine is built once and
    /// shared between the pipeline and the object emit so the
    /// expensive `create_target_machine` (~5-15 ms with host CPU +
    /// features) runs once per compile, not twice.
    /// `prof` records the three codegen sub-phases (HIR→IR build, LLVM
    /// optimisation, object emit + link) under `axle build --verbose`;
    /// pass `None` on every non-verbose path for zero overhead.
    pub fn compile_hir_to_binary(
        &self,
        hir: &axle_hir::HirProgram,
        output: &Path,
        prof: Option<&Profiler>,
    ) -> Result<(), Vec<CodegenError>> {
        let target = self.effective_target();
        // Surface a typed `RuntimeLibNotFound` before burning a full
        // codegen pass that would only blow up at lld anyway.
        crate::binary::verify_runtime_libs_available(&target).map_err(|e| vec![e])?;
        // Create the output's parent directory up-front, like the
        // object / asm / bitcode paths do. Without this, `axle build -o
        // dist/app` with a missing `dist/` would surface a low-level lld
        // "cannot open output file" error instead of the typed
        // `failed_to_create_dir`, an inconsistency across emit modes.
        ensure_parent_dir(output)?;

        let context = Context::create();
        let module = timed(prof, "ir-build", 1, || {
            self.prepare_user_module(hir, &context)
        })?;
        let machine = self.pass_target_machine()?;
        timed(prof, "llvm-opt", 1, || {
            self.run_passes(&module, machine.as_ref())
        })?;
        let link = self.link_config();
        let result = timed(prof, "emit+link", 1, || match machine {
            Some(m) => crate::binary::module_to_binary_with_machine(
                &module,
                &target,
                &m,
                self.reloc_mode(),
                output,
                &link,
            ),
            None => module_to_binary_with_cpu(
                &module,
                &target,
                TargetCpu::Generic,
                self.opt_level.to_inkwell(),
                self.reloc_mode(),
                output,
                &link,
            ),
        });
        result.map_err(|e| codegen_err_vec(crate::error::msg::failed_to_emit_binary(e)))
    }

    /// Compile a [`HirProgram`](axle_hir::HirProgram) straight to LLVM
    /// bitcode. Entry point for the stdlib build pipeline — skips the
    /// bitcode link + the layout pin (this very call produces the
    /// blobs that user compiles later link against).
    pub fn compile_hir_to_bitcode(
        &self,
        hir: &axle_hir::HirProgram,
    ) -> Result<Vec<u8>, Vec<CodegenError>> {
        let blob = self.blob_compiler();
        let context = Context::create();
        let module = blob.compile_module(hir, &context)?;
        // `compile_hir_to_bitcode` bypasses `prepare_user_module` (it
        // builds the very blobs user compiles later link against), so it
        // verifies through the same shared helper directly.
        super::pipeline::verify_module(&module)?;
        blob.run_passes(&module, blob.pass_target_machine()?.as_ref())?;
        // `as_slice()` includes inkwell's trailing nul terminator — that is
        // the byte layout `MemoryBuffer::create_from_memory_range` expects
        // back (it strips the nul via `len - 1`). Keep it: these bytes are
        // fed straight back into inkwell (stdlib fold, `merge_bitcodes`).
        // The strict-reader trim (for a `--emit=bitcode` file) happens at the
        // CLI write boundary, not here.
        Ok(module.write_bitcode_to_memory().as_slice().to_vec())
    }

    /// A configuration clone pinned to the invariants a relocatable
    /// bitcode blob must hold, whatever the caller set for a final
    /// binary: `PIC` (a blob user compiles later link against can never
    /// carry `Static`/absolute relocations) and external linkage on
    /// every body (`internal_linkage_default` off — a future flip of the
    /// default must not stamp `Internal` on stdlib/runtime bodies, which
    /// would break post-link resolution against them). Belt-and-suspenders
    /// over the fact that the build.rs blob path already uses a default
    /// `Compiler`.
    fn blob_compiler(&self) -> Self {
        self.clone()
            .with_reloc_mode(RelocMode::PIC)
            .with_internal_linkage_default(false)
    }

    /// Compile HIR to bitcode and write to `output`.
    pub fn compile_hir_to_bitcode_file(
        &self,
        hir: &axle_hir::HirProgram,
        output: &Path,
    ) -> Result<(), Vec<CodegenError>> {
        let bytes = self.compile_hir_to_bitcode(hir)?;
        ensure_parent_dir(output)?;
        std::fs::write(output, &bytes).map_err(|e| {
            codegen_err_vec(crate::error::msg::failed_to_write_file(output.display(), e))
        })
    }

    /// Compile HIR to a native assembly file (`.s`).
    pub fn compile_hir_to_asm(
        &self,
        hir: &axle_hir::HirProgram,
        output: &Path,
    ) -> Result<(), Vec<CodegenError>> {
        self.compile_hir_to_target_file(hir, output, FileType::Assembly)
    }

    /// Compile HIR to a native object file (`.o` / `.obj`) — no
    /// linker. Useful for `--emit=object` and incremental-link flows.
    pub fn compile_hir_to_object(
        &self,
        hir: &axle_hir::HirProgram,
        output: &Path,
    ) -> Result<(), Vec<CodegenError>> {
        self.compile_hir_to_target_file(hir, output, FileType::Object)
    }

    fn compile_hir_to_target_file(
        &self,
        hir: &axle_hir::HirProgram,
        output: &Path,
        file_type: FileType,
    ) -> Result<(), Vec<CodegenError>> {
        let context = Context::create();
        let module = self.prepare_user_module(hir, &context)?;
        self.run_passes(&module, self.pass_target_machine()?.as_ref())?;
        ensure_parent_dir(output)?;
        // `TargetCpu::Native` resolves to the *host* CPU name +
        // features, so it is only correct when the effective target is
        // the host. A cross-compile (`--target …`) must keep the
        // generic CPU — emitting host instructions for a foreign target
        // CPU would `SIGILL` there. Mirrors `host_tuned_cpu_attrs` on
        // the per-fn / pass-machine path.
        let host_target = self.effective_target() == TargetSpec::host();
        let cpu = if self.opt_level.enables_passes() && host_target {
            TargetCpu::Native
        } else {
            TargetCpu::Generic
        };
        crate::binary::write_module_to_file(
            &module,
            output,
            file_type,
            cpu,
            self.opt_level.to_inkwell(),
            self.reloc_mode(),
        )
        .map_err(|e| vec![e])
    }
}

/// `mkdir -p` for an output path's parent — shared by every entry
/// point that writes a file. No-op when the parent is `.` (current
/// dir) or already exists.
fn ensure_parent_dir(output: &Path) -> Result<(), Vec<CodegenError>> {
    let Some(parent) = output.parent() else {
        return Ok(());
    };
    if parent.as_os_str().is_empty() {
        return Ok(());
    }
    std::fs::create_dir_all(parent)
        .map_err(|e| codegen_err_vec(crate::error::msg::failed_to_create_dir(parent.display(), e)))
}

#[cfg(test)]
mod tests {
    use super::ensure_parent_dir;
    use crate::compiler::Compiler;
    use crate::target::{Arch, Platform, TargetSpec};
    use inkwell::targets::RelocMode;
    use std::path::Path;

    /// The bitcode blob path must stay `PIC` even when the source
    /// `Compiler` was configured for a final ELF/Linux executable
    /// (which would otherwise resolve to `Static`) — a relocatable blob
    /// with absolute relocations breaks the post-link user resolution.
    #[test]
    fn test_blob_compiler_forces_pic_over_final_exe_linux() {
        let compiler = Compiler::new("blob_test")
            .with_target(TargetSpec::new(Platform::Linux, Arch::X86_64))
            .with_final_exe(true)
            .with_internal_linkage_default(true);
        let blob = compiler.blob_compiler();
        assert_eq!(blob.reloc_mode(), RelocMode::PIC);
        assert!(
            !blob.internal_linkage_default,
            "a bitcode blob must keep every body external"
        );
    }

    /// A bare filename has an empty parent component — nothing to
    /// create, and turning that into an error would break the common
    /// `axle build -o app` invocation.
    #[test]
    fn test_ensure_parent_dir_bare_filename_is_noop_ok() {
        assert!(ensure_parent_dir(Path::new("just_a_file.txt")).is_ok());
    }

    /// A `./file` path resolves its parent to `.` (the current
    /// directory), which always exists — `create_dir_all(".")` must be
    /// a no-op success.
    #[test]
    fn test_ensure_parent_dir_dot_parent_is_noop_ok() {
        assert!(ensure_parent_dir(Path::new("./just_a_file.txt")).is_ok());
    }

    /// A missing nested parent chain must be created (`mkdir -p`
    /// semantics) so `axle build -o dist/app` with a fresh `dist/`
    /// yields the typed `failed_to_create_dir` path instead of a
    /// low-level "cannot open output file" from lld.
    #[test]
    fn test_ensure_parent_dir_creates_missing_nested_parent() {
        let tid = format!("{:?}", std::thread::current().id());
        let tid_num: String = tid.chars().filter(|c| c.is_ascii_digit()).collect();
        let base = std::env::temp_dir().join(format!(
            "axle_ensure_parent_dir_{}_{}",
            std::process::id(),
            tid_num
        ));
        let _ = std::fs::remove_dir_all(&base);
        let output = base.join("a").join("b").join("app.exe");

        let result = ensure_parent_dir(&output);
        let parent_exists = output.parent().map(|p| p.is_dir()).unwrap_or(false);
        let _ = std::fs::remove_dir_all(&base);

        assert!(result.is_ok(), "ensure_parent_dir must create the chain");
        assert!(parent_exists, "the nested parent chain must exist on disk");
    }
}

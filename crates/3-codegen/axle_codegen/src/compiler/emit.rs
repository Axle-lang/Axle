//! The [`Compiler`] entry points: HIR → IR text / binary / bitcode /
//! assembly / object. Each lowers through the shared
//! `prepare_user_module` pipeline (except the bitcode path, which
//! produces the blobs user compiles later link against) and emits via
//! `crate::binary`.

use super::Compiler;
use crate::binary::{
    module_to_binary_with_cpu, module_to_binary_with_machine, object_path, objects_to_binary,
    BinaryEmitPlan, MachineSource, ObjectEmit, TargetCpu,
};
use crate::error::llvm_err_vec as codegen_err_vec;
use crate::error::CodegenError;
use crate::target::TargetSpec;
use crate::timings::{EMIT_LINK, IR_BUILD, LLVM_OPT, REACH_PROBE, STAGE_DEPTH};
use crate::units::{self, EmittedSet, UnitPlan};
use axle_common::{timed, Profiler};
use inkwell::context::Context;
use inkwell::module::Module;
use inkwell::targets::{FileType, RelocMode};
use std::collections::HashSet;
use std::path::{Path, PathBuf};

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
        let module = self.prepare_user_module(hir, &context, &UnitPlan::whole_program())?;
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
        let module = self.prepare_user_module(hir, &context, &UnitPlan::whole_program())?;
        Ok(module.print_to_string().to_string())
    }

    /// Compile a [`HirProgram`](axle_hir::HirProgram) directly to a
    /// native binary.
    ///
    /// At `-O ≥ 1` the host-tuned target machine is built once and
    /// shared between the pipeline and the object emit, so the
    /// `create_target_machine` scrape of the host CPU name and feature
    /// string runs once per compile rather than twice.
    /// `prof` records codegen's stages under `axle build --verbose` — the
    /// HIR→IR build, the LLVM pipeline, and object emit + link, plus the
    /// reachability probe when the program is split across units
    /// ([`crate::timings`] holds every row name and depth). Pass `None` on
    /// every non-verbose path for zero overhead.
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

        let link = self.link_config();
        let plan = BinaryEmitPlan {
            target: &target,
            output,
            link: &link,
            reloc: self.reloc_mode(),
            prof,
        };
        // The whole-program module is built first whatever the unit count, and
        // it plays two parts. It is the single-module build, unchanged; and it
        // is the reachability probe a split build needs, because only a module
        // that has been through `internalize_post_link` + `globaldce` can say
        // which bodies the program actually reaches. A split build cannot
        // internalise a body another unit may call, so that question has to be
        // answered before the partition rather than after each unit's lowering.
        //
        // Which row it is filed under is decided *before* it is built, from
        // the HIR alone (`may_split`), so the stage carries the same memory
        // reading every other stage does — a duration filed after the fact
        // cannot.
        let context = Context::create();
        let row = if self.may_split(hir) {
            REACH_PROBE
        } else {
            IR_BUILD
        };
        let module = timed(prof, row, STAGE_DEPTH, || {
            self.prepare_user_module(hir, &context, &UnitPlan::whole_program())
        })?;
        let units = self.unit_plans(hir, &module);
        if units.len() <= 1 {
            return self.finish_single_module(&module, &plan);
        }
        // Nothing from the probe survives into the split build but the
        // partition: each unit lowers its own module in its own context.
        drop(module);
        drop(context);
        self.emit_split_binary(hir, &units, &plan)
    }

    /// Optimise and emit the whole-program module the binary path already
    /// built. This is the single-module build from `run_passes` onwards.
    fn finish_single_module(
        &self,
        module: &Module<'_>,
        plan: &BinaryEmitPlan<'_>,
    ) -> Result<(), Vec<CodegenError>> {
        let prof = plan.prof;
        let machine = self.pass_target_machine()?;
        timed(prof, LLVM_OPT, STAGE_DEPTH, || {
            self.run_passes(module, machine.as_ref())
        })?;
        let result = timed(prof, EMIT_LINK, STAGE_DEPTH, || match machine {
            Some(m) => module_to_binary_with_machine(module, &m, plan),
            None => module_to_binary_with_cpu(
                module,
                TargetCpu::Generic,
                self.opt_level.to_inkwell(),
                plan,
            ),
        });
        result.map_err(|e| codegen_err_vec(crate::error::msg::failed_to_emit_binary(e)))
    }

    /// The split binary path: one object per unit, built concurrently, then a
    /// single link over all of them.
    ///
    /// The link stays serial: it is one process over the whole program, and
    /// what it costs is a function of the archives on its command line rather
    /// than of how many objects precede them.
    fn emit_split_binary(
        &self,
        hir: &axle_hir::HirProgram,
        units: &[UnitPlan],
        plan: &BinaryEmitPlan<'_>,
    ) -> Result<(), Vec<CodegenError>> {
        let prof = plan.prof;
        timed(prof, EMIT_LINK, STAGE_DEPTH, || {
            objects_to_binary(plan, |scratch| {
                let objects: Vec<PathBuf> = (0..units.len())
                    .map(|index| object_path(scratch, plan.target, index))
                    .collect();
                super::parallel::emit_units(self, hir, units, &objects, prof)?;
                Ok(objects)
            })
        })
    }

    /// Whether this build can end up with more than one unit, decided from
    /// the HIR before any module exists.
    ///
    /// Only ever *over*-estimates: the weight is taken over every emittable
    /// body, and asking the built module for reachability can only remove
    /// some. So a `false` here is final — which is what lets the
    /// whole-program module be timed under its real name from the start
    /// instead of being named once its duration is already measured.
    fn may_split(&self, hir: &axle_hir::HirProgram) -> bool {
        match self.codegen_units {
            Some(n) => n > 1,
            None => {
                let all = EmittedSet::whole_program(hir);
                units::unit_count_for(units::total_weight(hir, &all), host_parallelism()) > 1
            }
        }
    }

    /// The codegen units this build emits, in unit order.
    ///
    /// An explicit `--codegen-units` wins; otherwise the count follows the
    /// program's stamped weight and the machine's parallelism
    /// ([`crate::units::unit_count_for`]). A cross-compile is not special here:
    /// the split is in how the program is lowered, not in what it is lowered
    /// to.
    fn unit_plans(&self, hir: &axle_hir::HirProgram, probe: &Module<'_>) -> Vec<UnitPlan> {
        // `Some(1)` is the pin, and it is answered without reading the probe at
        // all: the caller asked for the single-module build and gets it.
        if self.codegen_units == Some(1) {
            return vec![UnitPlan::whole_program()];
        }
        let emitted = EmittedSet::from_defined_symbols(hir, &defined_symbols(probe));
        // An explicit count is handed over as asked: `units::plan` holds the
        // ceiling for both paths, so it is not restated here.
        let requested = match self.codegen_units {
            Some(n) => n,
            None => units::unit_count_for(units::total_weight(hir, &emitted), host_parallelism()),
        };
        units::plan(hir, requested, &emitted)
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
        let module = blob.compile_module(hir, &context, &UnitPlan::whole_program())?;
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
        let module = self.prepare_user_module(hir, &context, &UnitPlan::whole_program())?;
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
        let emit = ObjectEmit {
            file_type,
            machine: MachineSource::Build {
                cpu,
                opt: self.opt_level.to_inkwell(),
                reloc: self.reloc_mode(),
            },
            prof: None,
        };
        crate::binary::write_module(&module, output, &emit).map_err(|e| vec![e])
    }
}

/// How many units the machine can build at once. One when the platform will
/// not say, which keeps a build that cannot ask from splitting into work it
/// has no threads for.
fn host_parallelism() -> usize {
    std::thread::available_parallelism()
        .map(std::num::NonZeroUsize::get)
        .unwrap_or(1)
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

/// The LLVM symbol of every function `module` **defines**.
///
/// Read after the module has been internalised and dead-stripped, so it is the
/// set the program actually reaches — the whole point of asking a built module
/// rather than the HIR. A bodyless declaration is not a definition and is
/// excluded; a name that is not valid UTF-8 cannot match an Axle symbol and is
/// dropped rather than lossily converted.
fn defined_symbols(module: &Module<'_>) -> HashSet<String> {
    module
        .get_functions()
        .filter(|f| f.count_basic_blocks() > 0)
        .filter_map(|f| f.get_name().to_str().ok().map(str::to_string))
        .collect()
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

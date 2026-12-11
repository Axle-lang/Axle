//! The [`Compiler`] entry points: HIR → IR text / binary / bitcode /
//! assembly / object.
//!
//! Each lowers through [`prepare_user_module`](Compiler::prepare_user_module)
//! and emits through [`crate::binary`]; the bitcode path bypasses it because it
//! produces the blobs user compiles later fold in.

use std::collections::HashSet;
use std::num::NonZeroUsize;
use std::path::{Path, PathBuf};
use std::{fs, thread};

use axle_codegen_lower::error::{llvm_err_vec as codegen_err_vec, CodegenError};
use axle_codegen_lower::units::{self, EmittedSet, UnitPlan};
use axle_common::{timed, Profiler};
use axle_link::system_libs::{HostPaths, SystemLibs};
use axle_link::RuntimeArchives;

use axle_codegen_llvm_kernel::ir::{Context, Function};
use axle_codegen_llvm_kernel::machine::{EmitFormat, Reloc};
use axle_codegen_llvm_kernel::module::Module;

use super::machine_level::MachineLevel;
use super::pipeline;
use super::{parallel, Compiler, DefaultLinkage};
use crate::binary::{
    self, module_to_binary_with_cpu, module_to_binary_with_machine, object_path, objects_to_binary,
    BinaryEmitPlan, MachineSource, ObjectEmit, TargetCpu,
};
use crate::error::msg;
use crate::post_link;
use crate::timings::{EMIT_LINK, IR_BUILD, LLVM_OPT, REACH_PROBE, STAGE_DEPTH};

impl Compiler {
    /// Compile a [`HirProgram`](axle_hir::HirProgram) to LLVM IR text, after
    /// the `extra_bitcodes` fold and the level's pass pipeline, so it matches
    /// what [`compile_hir_to_binary`](Self::compile_hir_to_binary) feeds the
    /// backend.
    pub fn compile_hir_to_ir_str(
        &self,
        hir: &axle_hir::HirProgram,
    ) -> Result<String, Vec<CodegenError>> {
        let context = Context::new();
        let module = self.prepare_user_module(hir, &context, &UnitPlan::whole_program())?;
        self.run_passes(&module, self.pass_target_machine()?.as_ref())?;
        Ok(module.ir_text())
    }

    /// Compile a [`HirProgram`](axle_hir::HirProgram) to LLVM IR text **as this
    /// crate emits it**, before `run_passes` touches it.
    ///
    /// [`compile_hir_to_ir_str`](Self::compile_hir_to_ir_str) prints the module
    /// after the pass pipeline, which from `-O1` is at least
    /// `always-inline,inline,mem2reg,sroa,early-cse,simplifycfg`
    /// (`OptLevel::pass_pipeline_spec`), so promoted allocas and folded callees
    /// hide how good the emitted module was.
    ///
    /// This is the artefact to measure what Axle hands LLVM: a redundant
    /// instruction visible here and absent there was cleaned up by the
    /// optimiser, not avoided by the compiler.
    ///
    /// `extra_bitcodes` are folded in, so it is the module the pipeline would
    /// have optimised.
    pub fn compile_hir_to_ir_str_raw(
        &self,
        hir: &axle_hir::HirProgram,
    ) -> Result<String, Vec<CodegenError>> {
        let context = Context::new();
        let module = self.prepare_user_module(hir, &context, &UnitPlan::whole_program())?;
        Ok(module.ir_text())
    }

    /// Lower `hir` to LLVM IR with no optimisation and run the module verifier,
    /// producing nothing: the answer to "would a build get past codegen".
    ///
    /// The module is the one [`Self::compile_hir_to_ir_str_raw`] prints, so a
    /// refusal here is the refusal `--emit=llvm-raw` reports, without rendering
    /// the text or touching the LLVM pass pipeline, the linker or the disk.
    pub fn verify_lowering(&self, hir: &axle_hir::HirProgram) -> Result<(), Vec<CodegenError>> {
        let context = Context::new();
        self.prepare_user_module(hir, &context, &UnitPlan::whole_program())?;
        Ok(())
    }

    /// Compile a [`HirProgram`](axle_hir::HirProgram) directly to a native
    /// binary.
    ///
    /// At `-O ≥ 2` the configured target machine is built once and shared
    /// between the pipeline and the object emit.
    ///
    /// `prof` records codegen's stages under `axle build --verbose`: the HIR→IR
    /// build, the LLVM pipeline, object emit + link, and the reachability probe
    /// when the program is split across units (`crate::timings` holds the
    /// rows). `None` costs nothing.
    pub fn compile_hir_to_binary(
        &self,
        hir: &axle_hir::HirProgram,
        output: &Path,
        prof: Option<&Profiler>,
    ) -> Result<(), Vec<CodegenError>> {
        let target = self.effective_target();

        // A typed `RuntimeLibNotFound` before a full codegen pass that would
        // only fail at lld.
        RuntimeArchives::locate(&target).map_err(|e| vec![e.into()])?;

        // Likewise for an `AXLE_SYSROOT` that cannot serve the link.
        SystemLibs::locate(&target, &HostPaths::from_environment()).map_err(|e| vec![e.into()])?;

        // Otherwise a missing `dist/` in `-o dist/app` surfaces as a low-level
        // lld error instead of `failed_to_create_dir`.
        ensure_parent_dir(output)?;

        let link = self.link_config();
        let plan = BinaryEmitPlan {
            target: &target,
            output,
            link: &link,
            reloc: self.reloc_mode(),
            prof,
        };

        // A program sema pruned already says which bodies are reached, so a
        // split is planned from the HIR and no module is built to find out.
        if let Some(units) = self.units_from_stamped_reach(hir) {
            return self.emit_split_binary(hir, &units, &plan);
        }

        // Otherwise the whole-program module is built first whatever the unit
        // count: it is the single-module build, and the reachability probe a
        // split needs when nothing was stamped, since then only
        // `internalize_post_link` + `globaldce` say which bodies are reached.
        // Its timing row is decided from the HIR alone (`may_split`) before it
        // is built, so the stage carries the same memory reading as every
        // other.
        let context = Context::new();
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

    /// Optimise and emit the whole-program module the binary path built: the
    /// single-module build from [`run_passes`](Self::run_passes) onwards.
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
                self.opt_level.to_machine(),
                plan,
            ),
        });
        result.map_err(|e| codegen_err_vec(msg::failed_to_emit_binary(e)))
    }

    /// The split binary path: one object per unit, built concurrently, then a
    /// single link over all of them. The link is serial: its cost follows the
    /// archives on its command line, not the number of objects.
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
                parallel::emit_units(self, hir, units, &objects, prof)?;
                Ok(objects)
            })
        })
    }

    /// Whether this build can end up with more than one unit, decided from the
    /// HIR before any module exists.
    ///
    /// Only over-estimates: the weight covers every emittable body and the
    /// built module's reachability can only remove some. A `false` is final,
    /// which lets the whole-program module be timed under its real row from
    /// the start.
    fn may_split(&self, hir: &axle_hir::HirProgram) -> bool {
        let all = EmittedSet::whole_program(hir);
        self.requested_unit_count(hir, &all) > 1
    }

    /// How many units the build asks for: the explicit `--codegen-units` when
    /// there is one, otherwise the count the emitted set's stamped weight and
    /// the machine's parallelism call for.
    fn requested_unit_count(&self, hir: &axle_hir::HirProgram, emitted: &EmittedSet) -> usize {
        match self.codegen_units {
            Some(n) => n,
            None => units::unit_count_for(units::total_weight(hir, emitted), host_parallelism()),
        }
    }

    /// The units of a split build planned from the reachability sema stamped,
    /// or `None` when there is none to read or the program fits one unit.
    ///
    /// "None to read" is a program in which no function is stamped unreached:
    /// either sema dropped nothing, or it was not asked to. Both take the
    /// probe below, which is always right and costs one whole-program module.
    fn units_from_stamped_reach(&self, hir: &axle_hir::HirProgram) -> Option<Vec<UnitPlan>> {
        if self.codegen_units == Some(1) {
            return None;
        }
        if !units::reach_is_stamped(hir) {
            return None;
        }
        let emitted = EmittedSet::whole_program(hir);
        let requested = self.requested_unit_count(hir, &emitted);
        let units = units::plan(hir, requested, &emitted);
        (units.len() > 1).then_some(units)
    }

    /// The codegen units this build emits, in unit order.
    ///
    /// An explicit `--codegen-units` wins; otherwise the count follows the
    /// program's stamped weight and the machine's parallelism
    /// ([`axle_codegen_lower::units::unit_count_for`]), cross-compile included.
    fn unit_plans(&self, hir: &axle_hir::HirProgram, probe: &Module<'_>) -> Vec<UnitPlan> {
        // The pin is answered without reading the probe.
        if self.codegen_units == Some(1) {
            return vec![UnitPlan::whole_program()];
        }
        let emitted = EmittedSet::from_defined_symbols(hir, &defined_symbols(probe));
        // `units::plan` holds the ceiling for both paths.
        let requested = self.requested_unit_count(hir, &emitted);
        units::plan(hir, requested, &emitted)
    }

    /// Compile a [`HirProgram`](axle_hir::HirProgram) straight to LLVM
    /// bitcode, the stdlib build's entry point. It skips the bitcode fold and
    /// the layout pin: it produces the blobs user compiles fold in.
    pub fn compile_hir_to_bitcode(
        &self,
        hir: &axle_hir::HirProgram,
    ) -> Result<Vec<u8>, Vec<CodegenError>> {
        let blob = self.blob_compiler();
        let context = Context::new();
        let module = blob.compile_module(hir, &context, &UnitPlan::whole_program())?;
        // An `--emit bitcode` artefact is linked by a foreign tool that never
        // runs the post-link pass, so the probes and unwind tables are stamped
        // and the module verified here.
        post_link::stamp_stack_probes(&module, &blob.effective_target());
        post_link::stamp_unwind_tables(&module);
        pipeline::verify_module(&module)?;
        blob.run_passes(&module, blob.pass_target_machine()?.as_ref())?;
        // `Module::bitcode` ends with the nul terminator the kernel's reader
        // expects; the CLI trims it for strict readers at its write boundary.
        Ok(module.bitcode())
    }

    /// A clone pinned to what a relocatable bitcode blob must hold whatever
    /// the caller set for a final binary: `PIC` (absolute relocations would
    /// break user compiles that fold the blob in) and external linkage on every
    /// body (`Internal` stdlib or runtime bodies would break post-link
    /// resolution against them).
    fn blob_compiler(&self) -> Self {
        self.clone()
            .with_reloc_mode(Reloc::Pic)
            .with_internal_linkage_default(DefaultLinkage::External)
    }

    /// Compile HIR to bitcode and write it to `output`, creating its parent
    /// directory.
    pub fn compile_hir_to_bitcode_file(
        &self,
        hir: &axle_hir::HirProgram,
        output: &Path,
    ) -> Result<(), Vec<CodegenError>> {
        let bytes = self.compile_hir_to_bitcode(hir)?;
        ensure_parent_dir(output)?;
        fs::write(output, &bytes)
            .map_err(|e| codegen_err_vec(msg::failed_to_write_file(output.display(), e)))
    }

    /// Compile HIR to a native assembly file (`.s`).
    pub fn compile_hir_to_asm(
        &self,
        hir: &axle_hir::HirProgram,
        output: &Path,
    ) -> Result<(), Vec<CodegenError>> {
        self.compile_hir_to_target_file(hir, output, EmitFormat::Assembly)
    }

    /// Compile HIR to a native object file (`.o` / `.obj`), unlinked
    /// (`--emit=object`).
    pub fn compile_hir_to_object(
        &self,
        hir: &axle_hir::HirProgram,
        output: &Path,
    ) -> Result<(), Vec<CodegenError>> {
        self.compile_hir_to_target_file(hir, output, EmitFormat::Object)
    }

    /// Compile, run the passes, and write `file_type` to `output`.
    ///
    /// The artefact is written through the machine the passes ran on, as the
    /// binary path does: it carries `--target-cpu` / `--target-features`,
    /// where a machine rebuilt for the host would lend its own features to
    /// every function the flags left without a `target-features` attribute.
    /// Below `-O2` no pass machine exists and the emit machine is generic.
    fn compile_hir_to_target_file(
        &self,
        hir: &axle_hir::HirProgram,
        output: &Path,
        file_type: EmitFormat,
    ) -> Result<(), Vec<CodegenError>> {
        let context = Context::new();
        let module = self.prepare_user_module(hir, &context, &UnitPlan::whole_program())?;
        let machine = self.pass_target_machine()?;
        self.run_passes(&module, machine.as_ref())?;
        ensure_parent_dir(output)?;
        let emit = ObjectEmit {
            file_type,
            machine: match &machine {
                Some(m) => MachineSource::Shared(m),
                None => MachineSource::Build {
                    cpu: TargetCpu::Generic,
                    opt: self.opt_level.to_machine(),
                    reloc: self.reloc_mode(),
                },
            },
            prof: None,
        };
        binary::write_module(&module, output, &emit).map_err(|e| vec![e])
    }
}

/// How many units the machine can build at once; one when the platform will
/// not say, so such a build does not split into work it has no threads for.
fn host_parallelism() -> usize {
    thread::available_parallelism()
        .map(NonZeroUsize::get)
        .unwrap_or(1)
}

/// `mkdir -p` for an output path's parent; a no-op for a bare filename or an
/// existing directory.
fn ensure_parent_dir(output: &Path) -> Result<(), Vec<CodegenError>> {
    let Some(parent) = output.parent() else {
        return Ok(());
    };
    if parent.as_os_str().is_empty() {
        return Ok(());
    }
    fs::create_dir_all(parent)
        .map_err(|e| codegen_err_vec(msg::failed_to_create_dir(parent.display(), e)))
}

/// The LLVM symbol of every function `module` **defines**.
///
/// Read after internalisation and dead-stripping, so it is the set the program
/// reaches, which the HIR cannot say. A bodyless declaration is excluded; a
/// name that is not valid UTF-8 cannot match an Axle symbol and is dropped
/// rather than lossily converted.
fn defined_symbols(module: &Module<'_>) -> HashSet<String> {
    module
        .functions()
        .filter(|f| f.block_count() > 0)
        .map(Function::name)
        .collect()
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};
    use std::{env, fs, process, thread};

    use axle_codegen_llvm_kernel::calls::FnParams;
    use axle_codegen_llvm_kernel::ir::Context;
    use axle_codegen_llvm_kernel::machine::Reloc;

    use axle_common::target::{Arch, Platform, Target};
    use axle_diagnostics::Span;
    use axle_hir::{
        HirBlock, HirExpr, HirExprKind, HirFunction, HirNodeId, HirProgram, HirStmt, HirStmtKind,
        HirType, Reach,
    };

    use super::{defined_symbols, ensure_parent_dir};
    use crate::compiler::{Compiler, DefaultLinkage, FinalArtifact};
    use axle_codegen_lower::error::CodegenError;

    /// A final ELF/Linux executable would resolve to `Static`, but the blob
    /// path stays `PIC`: absolute relocations in a relocatable blob break the
    /// post-link user resolution.
    #[test]
    fn test_blob_compiler_forces_pic_over_final_exe_linux() {
        let compiler = Compiler::new("blob_test")
            .with_target(Target {
                os: Platform::Linux,
                arch: Arch::X86_64,
            })
            .with_final_exe(FinalArtifact::Executable)
            .with_internal_linkage_default(DefaultLinkage::Internal);
        let blob = compiler.blob_compiler();
        assert_eq!(blob.reloc_mode(), Reloc::Pic);
        assert!(
            !blob.internal_linkage_default.is_internal(),
            "a bitcode blob must keep every body external"
        );
    }

    /// A bare filename has an empty parent, which must not be an error
    /// (`axle build -o app`).
    #[test]
    fn test_ensure_parent_dir_bare_filename_is_noop_ok() {
        assert!(ensure_parent_dir(Path::new("just_a_file.txt")).is_ok());
    }

    /// A `./file` path's parent is `.`, which always exists.
    #[test]
    fn test_ensure_parent_dir_dot_parent_is_noop_ok() {
        assert!(ensure_parent_dir(Path::new("./just_a_file.txt")).is_ok());
    }

    /// A missing nested parent chain is created, so `axle build -o dist/app`
    /// with a fresh `dist/` does not fail with lld's "cannot open output file".
    #[test]
    fn test_ensure_parent_dir_creates_missing_nested_parent() {
        let tid = format!("{:?}", thread::current().id());
        let tid_num: String = tid.chars().filter(|c| c.is_ascii_digit()).collect();
        let base = env::temp_dir().join(format!(
            "axle_ensure_parent_dir_{}_{}",
            process::id(),
            tid_num
        ));
        let _ = fs::remove_dir_all(&base);
        let output = base.join("a").join("b").join("app.exe");

        let result = ensure_parent_dir(&output);
        let parent_exists = output.parent().map(|p| p.is_dir()).unwrap_or(false);
        let _ = fs::remove_dir_all(&base);

        assert!(result.is_ok(), "ensure_parent_dir must create the chain");
        assert!(parent_exists, "the nested parent chain must exist on disk");
    }

    /// A program returning `value` from a function of type `i32`.
    fn returning(value: HirExpr) -> HirProgram {
        let f = HirFunction {
            name: "f".into(),
            return_type: HirType::I32,
            body: HirBlock::new(
                vec![HirStmt::new(
                    HirStmtKind::Return(Some(value)),
                    Span::dummy(),
                )],
                Span::dummy(),
            ),
            span: Span::dummy(),
            ..Default::default()
        };
        let mut hir = HirProgram::new();
        hir.push_function(f);
        hir
    }

    /// The deep check's answer for a program codegen lowers.
    #[test]
    fn test_verify_lowering_accepts_a_program_that_lowers() {
        let value = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::IntLiteral(7),
        );
        let hir = returning(value);
        assert!(Compiler::new("deep_ok").verify_lowering(&hir).is_ok());
    }

    /// A HIR sema should have stopped is a program only codegen refuses: the case
    /// `axle check` cannot see and `check --deep` exists to report.
    #[test]
    fn test_verify_lowering_reports_what_only_codegen_refuses() {
        let hir = returning(HirExpr::error(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
        ));
        let errors = Compiler::new("deep_refused")
            .verify_lowering(&hir)
            .expect_err("an Error node must be refused by the lowering");
        assert!(
            errors
                .iter()
                .any(|e| matches!(e, CodegenError::Internal { .. })),
            "{errors:?}"
        );
    }

    /// The first bytes of a raw LLVM bitcode module.
    const BITCODE_MAGIC: [u8; 4] = [b'B', b'C', 0xC0, 0xDE];

    /// The first bytes of an ELF object, the form `--emit=object` takes on Linux.
    #[cfg(target_os = "linux")]
    const ELF_MAGIC: [u8; 4] = [0x7f, b'E', b'L', b'F'];

    /// A function `name` that returns the literal seven, with the reachability
    /// the test sets: the unit planner counts only what is reached.
    fn seven_returning(name: &str, reach: Reach) -> HirFunction {
        let seven = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::IntLiteral(7),
        );
        HirFunction {
            name: name.into(),
            return_type: HirType::I32,
            body: HirBlock::new(
                vec![HirStmt::new(
                    HirStmtKind::Return(Some(seven)),
                    Span::dummy(),
                )],
                Span::dummy(),
            ),
            span: Span::dummy(),
            reach,
            ..Default::default()
        }
    }

    /// A program holding `functions` in declaration order.
    fn program_of(functions: Vec<HirFunction>) -> HirProgram {
        let mut hir = HirProgram::new();
        for function in functions {
            hir.push_function(function);
        }
        hir
    }

    /// A Linux x86-64 compiler, so the output format does not follow the host.
    fn linux_compiler(module_name: &str) -> Compiler {
        Compiler::new(module_name).with_target(Target {
            os: Platform::Linux,
            arch: Arch::X86_64,
        })
    }

    /// A directory unique to this test process, emptied before use; the test
    /// that makes it removes it.
    fn scratch_dir(name: &str) -> PathBuf {
        let dir = env::temp_dir().join(format!("axle_emit_{name}_{}", process::id()));
        let _ = fs::remove_dir_all(&dir);
        dir
    }

    /// A pinned single unit answers "no split" whatever the program weighs, so
    /// the whole-program module keeps its own timing row.
    #[test]
    fn test_may_split_pinned_single_unit_is_false() {
        let hir = program_of(vec![seven_returning("f", Reach::Reached)]);
        assert!(!Compiler::new("pin_one")
            .with_codegen_units(Some(1))
            .may_split(&hir));
    }

    /// A pinned count above one splits whatever the program weighs.
    #[test]
    fn test_may_split_pinned_several_units_is_true() {
        let hir = program_of(vec![seven_returning("f", Reach::Reached)]);
        assert!(Compiler::new("pin_two")
            .with_codegen_units(Some(2))
            .may_split(&hir));
    }

    /// Without stamped reachability there is no split to plan from the HIR, so
    /// the built module is probed instead.
    #[test]
    fn test_units_from_stamped_reach_unstamped_program_is_none() {
        let hir = program_of(vec![
            seven_returning("a", Reach::Reached),
            seven_returning("b", Reach::Reached),
        ]);
        let units = Compiler::new("unstamped")
            .with_codegen_units(Some(2))
            .units_from_stamped_reach(&hir);
        assert!(
            units.is_none(),
            "a program with no stamped reach has no plan"
        );
    }

    /// A body sema dropped is not emitted, so two reached bodies plan two units
    /// and the dropped one takes no place in either.
    #[test]
    fn test_units_from_stamped_reach_plans_only_the_reached_bodies() {
        let hir = program_of(vec![
            seven_returning("a", Reach::Reached),
            seven_returning("dropped", Reach::Unreached),
            seven_returning("c", Reach::Reached),
        ]);
        let units = Compiler::new("stamped")
            .with_codegen_units(Some(2))
            .units_from_stamped_reach(&hir);
        assert_eq!(units.map(|units| units.len()), Some(2));
    }

    /// The single-module pin answers the whole program without reading the
    /// probe, so a `--codegen-units=1` build never depends on what it holds.
    #[test]
    fn test_unit_plans_pinned_single_unit_is_the_whole_program() {
        let hir = program_of(vec![seven_returning("f", Reach::Reached)]);
        let context = Context::new();
        let probe = context.open_module("probe");
        let plans = Compiler::new("pin_plan")
            .with_codegen_units(Some(1))
            .unit_plans(&hir, &probe);
        assert_eq!(plans.len(), 1);
        assert!(plans[0].is_whole_program());
    }

    /// Only a defined symbol is a body the binary holds: a bodyless declaration
    /// in the module is not counted.
    #[test]
    fn test_defined_symbols_excludes_bodyless_declarations() {
        let context = Context::new();
        let module = context.open_module("symbols");
        module.declare_function(
            "declared_only",
            FnParams::new().fn_type_void(context.types()),
            None,
        );
        let defined = module.declare_function(
            "defined_here",
            FnParams::new().fn_type_void(context.types()),
            None,
        );
        let builder = context.open_builder();
        let entry = builder.ir().append_in(defined, "entry");
        builder.ir().position(entry);
        builder.ir().ret(None).expect("ret must build");

        let symbols = defined_symbols(&module);
        assert!(symbols.contains("defined_here"));
        assert!(!symbols.contains("declared_only"));
    }

    /// Raw IR is the module as this crate emits it: the defined function and its
    /// constant return are present.
    #[test]
    fn test_compile_hir_to_ir_str_raw_prints_the_emitted_return() {
        let hir = program_of(vec![seven_returning("f", Reach::Reached)]);
        let ir = Compiler::new("raw_ir")
            .compile_hir_to_ir_str_raw(&hir)
            .expect("the program lowers");
        assert!(ir.contains("define "), "{ir}");
        assert!(ir.contains("ret i32 7"), "{ir}");
    }

    /// The bitcode door writes LLVM bitcode, whose first bytes are the magic
    /// every bitcode reader checks.
    #[test]
    fn test_compile_hir_to_bitcode_starts_with_the_bitcode_magic() {
        let hir = program_of(vec![seven_returning("f", Reach::Reached)]);
        let bytes = linux_compiler("bitcode_magic")
            .compile_hir_to_bitcode(&hir)
            .expect("the program lowers");
        assert!(bytes.starts_with(&BITCODE_MAGIC), "{bytes:02x?}");
    }

    /// A program only codegen refuses is refused by the bitcode door as well, not
    /// written out as a blob.
    #[test]
    fn test_compile_hir_to_bitcode_refuses_an_error_node() {
        let hir = returning(HirExpr::error(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
        ));
        assert!(Compiler::new("bitcode_refused")
            .compile_hir_to_bitcode(&hir)
            .is_err());
    }

    /// The bitcode file door creates the missing parent directory before it
    /// writes, as the other output doors do.
    #[test]
    fn test_compile_hir_to_bitcode_file_creates_its_parent_directory() {
        let hir = program_of(vec![seven_returning("f", Reach::Reached)]);
        let dir = scratch_dir("bitcode_file");
        let output = dir.join("nested").join("module.bc");
        linux_compiler("bitcode_file")
            .compile_hir_to_bitcode_file(&hir, &output)
            .expect("the file is written");
        let bytes = fs::read(&output).expect("the bitcode file exists");
        let _ = fs::remove_dir_all(&dir);
        assert!(bytes.starts_with(&BITCODE_MAGIC));
    }

    /// `--emit=object` on Linux is an ELF file, the form a linker consumes.
    #[cfg(target_os = "linux")]
    #[test]
    fn test_compile_hir_to_object_writes_an_elf_object() {
        let hir = program_of(vec![seven_returning("f", Reach::Reached)]);
        let dir = scratch_dir("object");
        let output = dir.join("out.o");
        linux_compiler("object")
            .compile_hir_to_object(&hir, &output)
            .expect("the object emits");
        let bytes = fs::read(&output).expect("the object file is written");
        let _ = fs::remove_dir_all(&dir);
        assert!(bytes.starts_with(&ELF_MAGIC));
    }

    /// `--emit=asm` writes text in which the function's return is spelled as an
    /// instruction, a form an object file never carries.
    #[cfg(target_os = "linux")]
    #[test]
    fn test_compile_hir_to_asm_writes_text_with_a_return_instruction() {
        let hir = program_of(vec![seven_returning("f", Reach::Reached)]);
        let dir = scratch_dir("asm");
        let output = dir.join("out.s");
        linux_compiler("asm")
            .compile_hir_to_asm(&hir, &output)
            .expect("the assembly emits");
        let text = fs::read_to_string(&output).expect("the assembly is UTF-8 text");
        let _ = fs::remove_dir_all(&dir);
        assert!(text.contains("\tret"), "{text}");
    }
}

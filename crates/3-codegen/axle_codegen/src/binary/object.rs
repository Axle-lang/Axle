//! Stage 1 of binary emission: LLVM Module → native object file.
//!
//! Owns the inkwell `TargetMachine` setup, the scratch tempdir, and
//! the orchestration entrypoints (`module_to_binary`, `ir_to_binary`)
//! that compose object emission with linking.

use std::fs;
use std::path::{Path, PathBuf};

use inkwell::context::Context;
use inkwell::memory_buffer::MemoryBuffer;
use inkwell::module::Module;
use inkwell::targets::{FileType, RelocMode};
use inkwell::OptimizationLevel;

use crate::binary::linker::{link_to_executable, LinkConfig};
use crate::error::{emit_err, CodegenError};
use crate::target::TargetSpec;
use axle_common::abi::libraries;

const OBJ_FILE_WINDOWS: &str = "module.obj";
const OBJ_FILE_UNIX: &str = "module.o";

const BUILD_DIR_PREFIX: &str = "build_";

/// LLVM diagnostic label for the buffer wrapping an IR-text input in
/// [`ir_to_binary`].
const IR_TEXT_BUFFER_LABEL: &str = "module";

const GENERIC_CPU: &str = "generic";

/// Which CPU to target when emitting object code. `Generic` favours
/// reproducibility (same bytes on any x86-64 host); `Native` switches
/// to the host CPU + features, costing portability but unlocking
/// AVX/SSE in tight loops. `Native` is only correct when the emit
/// target is the host — a cross-compile must use `Generic`, else the
/// host's instructions land in an object for a foreign target CPU
/// (`SIGILL` at runtime). Callers gate the choice accordingly.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TargetCpu {
    #[default]
    Generic,
    Native,
}

/// Emit a Module to a native executable via the LLVM toolchain.
///
/// Pipeline:
/// 1. Tag the module with `target.triple()` so inkwell's
///    `TargetMachine` generates code for the right architecture.
/// 2. Compile the Module to a native object file.
/// 3. Hand the object file off to the linker stage (`link_to_executable`),
///    which selects `lld-link` (Windows target) or drives lld through
///    `cc -fuse-ld=lld` (Unix target).
///
/// `target` drives triple selection, the `.obj` vs `.o` extension,
/// and the linker choice — anything that reads `cfg!(windows)` here
/// would silently ignore cross-compile requests.
pub fn module_to_binary(
    _context: &Context,
    module: &Module,
    target: &TargetSpec,
    output: &Path,
) -> Result<(), CodegenError> {
    module_to_binary_with_cpu(
        module,
        target,
        TargetCpu::Generic,
        OptimizationLevel::Default,
        axle_codegen_kernel::DEFAULT_RELOC,
        output,
        &LinkConfig::default(),
    )
}

/// CPU-aware variant of [`module_to_binary`]. `Compiler` calls this
/// directly so `-O >= 1` can opt into the host CPU + features and
/// hand the user-requested `OptimizationLevel` to LLVM's code-gen
/// scheduler. Ad-hoc callers of [`module_to_binary`] keep the
/// default `OptimizationLevel::Default` / `TargetCpu::Generic` mix.
pub fn module_to_binary_with_cpu(
    module: &Module,
    target: &TargetSpec,
    cpu: TargetCpu,
    opt: OptimizationLevel,
    reloc: RelocMode,
    output: &Path,
    link: &LinkConfig,
) -> Result<(), CodegenError> {
    crate::pin_module_layout(module, target.triple());
    emit_and_link(target, output, link, reloc, |obj_file| {
        compile_module_to_object(module, obj_file, cpu, opt, reloc)
    })
}

/// Variant of [`module_to_binary_with_cpu`] that reuses a target
/// machine the caller already built. Lets `Compiler::compile_hir_to_binary`
/// share the same machine across `run_passes` AND object emit,
/// skipping a second `create_target_machine` call (~5-15 ms with
/// host CPU + features). `reloc` is passed alongside because a built
/// `TargetMachine` exposes no getter for its relocation model, yet the
/// linker stage needs it to decide `-no-pie`; it must match the model
/// the caller built `machine` with.
pub fn module_to_binary_with_machine(
    module: &Module,
    target: &TargetSpec,
    machine: &inkwell::targets::TargetMachine,
    reloc: RelocMode,
    output: &Path,
    link: &LinkConfig,
) -> Result<(), CodegenError> {
    crate::pin_module_layout(module, target.triple());
    emit_and_link(target, output, link, reloc, |obj_file| {
        machine
            .write_to_file(module, FileType::Object, obj_file)
            .map_err(|e| emit_err(crate::error::msg::emit_object_failed(e)))
    })
}

/// Set up the per-build scratch dir + object-file path, run `write_obj`
/// to emit the object into it, then link the object into `output`.
/// Shared by the CPU-aware and pre-built-machine object-emit entry
/// points; the `TempBuildDir` `Drop` still cleans up the scratch dir on
/// any `?` short-circuit out of `write_obj` or the link step.
fn emit_and_link(
    target: &TargetSpec,
    output: &Path,
    link: &LinkConfig,
    reloc: RelocMode,
    write_obj: impl FnOnce(&Path) -> Result<(), CodegenError>,
) -> Result<(), CodegenError> {
    let scratch = TempBuildDir::new()?;
    let obj_file = scratch.path().join(if target.is_windows() {
        OBJ_FILE_WINDOWS
    } else {
        OBJ_FILE_UNIX
    });
    write_obj(&obj_file)?;
    link_to_executable(target, scratch.path(), &obj_file, output, reloc, link)?;
    Ok(())
}

/// RAII guard for the per-build scratch directory: `Drop` removes the
/// directory even when an outer `?` short-circuits past the explicit
/// cleanup site.
struct TempBuildDir {
    path: PathBuf,
}

impl TempBuildDir {
    fn new() -> Result<Self, CodegenError> {
        let path = create_temp_dir()?;
        Ok(Self { path })
    }

    fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for TempBuildDir {
    fn drop(&mut self) {
        if let Err(e) = fs::remove_dir_all(&self.path) {
            eprintln!(
                "Warning: Failed to clean up temporary directory {:?}: {}",
                self.path, e
            );
        }
    }
}

/// Parse a textual LLVM IR string and emit it as a native executable.
///
/// Kept around for callers that still hand IR strings instead of
/// building a `Module` directly (tests, replays).
pub fn ir_to_binary(ir: &str, target: &TargetSpec, output: &Path) -> Result<(), CodegenError> {
    let context = Context::create();
    let memory_buffer = MemoryBuffer::create_from_memory_range(ir.as_bytes(), IR_TEXT_BUFFER_LABEL);
    let module = context
        .create_module_from_ir(memory_buffer)
        .map_err(|e| emit_err(crate::error::msg::parse_llvm_ir_failed(e)))?;
    module_to_binary(&context, &module, target, output)
}

fn compile_module_to_object(
    module: &Module,
    obj_file: &Path,
    cpu: TargetCpu,
    opt: OptimizationLevel,
    reloc: RelocMode,
) -> Result<(), CodegenError> {
    write_module_to_file(module, obj_file, FileType::Object, cpu, opt, reloc)
}

/// Lower `module` to either an object file (`.o` / `.obj`) or a
/// native assembly file (`.s`), using the module's embedded triple
/// and the requested CPU + optimisation shape. Shared by
/// `compile_module_to_object` (object files behind the linker) and
/// the `--emit=asm` / `--emit=object` CLI paths.
pub(crate) fn write_module_to_file(
    module: &Module,
    output: &Path,
    file_type: FileType,
    cpu: TargetCpu,
    opt: OptimizationLevel,
    reloc: RelocMode,
) -> Result<(), CodegenError> {
    let target_triple = module.get_triple();
    // Triple-aware init: native-only for the host (cheap), full init
    // for cross-compile (paid once per process). Avoids forcing every
    // host build to pay the heavyweight all-targets registration.
    crate::ensure_targets_for_triple(&target_triple.as_str().to_string_lossy());

    // When the caller asks for the host CPU, surface
    // its name + feature string to LLVM so tight loops light up
    // AVX2 / SSE4 / etc. `Generic` keeps the safe default for
    // reproducible outputs (CI, stdlib bitcode, …).
    let (cpu_name, cpu_features): (String, String) = match cpu {
        TargetCpu::Generic => (GENERIC_CPU.to_string(), String::new()),
        TargetCpu::Native => (
            inkwell::targets::TargetMachine::get_host_cpu_name().to_string(),
            inkwell::targets::TargetMachine::get_host_cpu_features().to_string(),
        ),
    };

    let target_machine = axle_codegen_kernel::build_machine(
        &target_triple,
        &cpu_name,
        &cpu_features,
        opt,
        reloc,
        axle_codegen_kernel::DEFAULT_CODE_MODEL,
    )
    .map_err(object_machine_error)?;

    // Verify at the single emit choke point every path funnels through.
    // `prepare_user_module` verifies the compile path before its LLVM passes,
    // but `ir_to_binary` (replay / test) and the bare `--emit=object|asm`
    // paths skip it — so without this, an invalid module reaches the backend
    // and a broken object is written with no diagnostic. Making the check
    // universal here is what lets the crate claim every emit path is verified.
    module
        .verify()
        .map_err(|e| emit_err(crate::error::msg::module_verify_failed(e.to_string())))?;

    target_machine
        .write_to_file(module, file_type, output)
        .map_err(|e| emit_err(crate::error::msg::emit_object_failed(e)))?;

    Ok(())
}

/// Map a kernel [`TargetMachineError`](axle_codegen_kernel::TargetMachineError)
/// onto the object-emit diagnostic factories, preserving the distinct
/// "triple lookup failed" vs "machine creation failed" messages.
fn object_machine_error(e: axle_codegen_kernel::TargetMachineError) -> CodegenError {
    match e {
        axle_codegen_kernel::TargetMachineError::UnknownTriple(detail) => {
            emit_err(crate::error::msg::target_lookup_failed(detail))
        }
        axle_codegen_kernel::TargetMachineError::MachineUnavailable => {
            emit_err(crate::error::msg::target_machine_create_failed())
        }
    }
}

/// Allocate a per-build scratch directory for object + linker
/// artefacts. The leaf name combines PID + thread id + a
/// monotonically incremented sequence + a nanosecond timestamp
/// so multiple concurrent compiles in the same process can never
/// collide — important for the parallel test harnesses
/// (`tests/euler.rs`) that drive several compiles at once.
///
/// PID disambiguates against other `axle` invocations; thread id
/// plus sequence guarantee uniqueness inside one process even
/// when the system clock has too coarse a resolution to
/// distinguish two near-simultaneous calls. The timestamp is
/// kept for human debuggability of leftover scratch directories.
fn create_temp_dir() -> Result<PathBuf, CodegenError> {
    use std::sync::atomic::{AtomicU64, Ordering};
    static SEQ: AtomicU64 = AtomicU64::new(0);

    let temp_base = std::env::temp_dir().join(libraries::BUILD_SCRATCH_BASE);
    fs::create_dir_all(&temp_base)
        .map_err(|e| emit_err(crate::error::msg::temp_dir_create_failed(e)))?;

    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let seq = SEQ.fetch_add(1, Ordering::Relaxed);
    // ThreadId's Debug repr is `ThreadId(N)` — strip the wrapper
    // so the leaf path stays filesystem-friendly.
    let tid = format!("{:?}", std::thread::current().id());
    let tid_num: String = tid.chars().filter(|c| c.is_ascii_digit()).collect();
    let unique_dir = temp_base.join(format!(
        "{}{}_t{}_s{}_{}",
        BUILD_DIR_PREFIX,
        std::process::id(),
        tid_num,
        seq,
        nonce
    ));
    fs::create_dir_all(&unique_dir)
        .map_err(|e| emit_err(crate::error::msg::unique_temp_dir_create_failed(e)))?;

    Ok(unique_dir)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `TargetCpu::Native` must hand LLVM a real host CPU name,
    /// not the empty string. Some hosts return
    /// "generic" if features aren't initialised — but the name is
    /// still set, so this guards against the *empty* failure mode
    /// where `create_target_machine` silently falls back.
    #[test]
    fn host_cpu_resolves_to_a_non_empty_name() {
        crate::ensure_llvm_targets_initialized();
        let name = inkwell::targets::TargetMachine::get_host_cpu_name().to_string();
        assert!(!name.is_empty(), "host CPU name must be non-empty");
    }

    /// `TargetCpu::default()` keeps the generic CPU — an accidental
    /// flip to `Native` would silently change reproducibility for
    /// every caller of `module_to_binary` (which forwards the
    /// default).
    #[test]
    fn default_target_cpu_is_generic() {
        assert_eq!(TargetCpu::default(), TargetCpu::Generic);
    }

    #[test]
    fn test_create_temp_dir() {
        let result = create_temp_dir();
        assert!(result.is_ok());
        if let Ok(dir) = result {
            assert!(dir.exists());
            let _ = fs::remove_dir_all(dir);
        }
    }

    /// The emit choke point must verify: an unverifiable module (a block
    /// with no terminator — the same shape `verify_module` catches upstream)
    /// must surface a typed error and leave no object on disk, instead of
    /// handing invalid IR to the backend. Guards the `ir_to_binary` / bare
    /// `--emit` paths that skip the pre-pass verify.
    #[test]
    fn write_module_rejects_an_unverifiable_module() {
        use inkwell::context::Context;
        use inkwell::targets::TargetMachine;

        crate::ensure_llvm_targets_initialized();
        let ctx = Context::create();
        let module = ctx.create_module("bad_emit");
        module.set_triple(&TargetMachine::get_default_triple());
        // Entry block with no terminator: builds fine, fails verify.
        let fn_ty = ctx.void_type().fn_type(&[], false);
        let f = module.add_function("f", fn_ty, None);
        let _entry = ctx.append_basic_block(f, "entry");

        let out = std::env::temp_dir().join(format!("axle_bad_emit_{}.o", std::process::id()));
        let _ = fs::remove_file(&out);
        let result = write_module_to_file(
            &module,
            &out,
            FileType::Object,
            TargetCpu::Generic,
            OptimizationLevel::None,
            RelocMode::PIC,
        );
        assert!(
            result.is_err(),
            "an unverifiable module must not be written to disk"
        );
        assert!(
            !out.exists(),
            "no object file may be produced for an invalid module"
        );
        let _ = fs::remove_file(&out);
    }
}

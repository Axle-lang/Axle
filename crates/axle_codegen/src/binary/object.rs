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
use inkwell::targets::{CodeModel, FileType, InitializationConfig, RelocMode, Target};
use inkwell::OptimizationLevel;

use crate::binary::linker::link_to_executable;
use crate::error::{emit_err, CodegenError};
use crate::target::TargetSpec;
use axle_common::abi::libraries;

const OBJ_FILE_WINDOWS: &str = "module.obj";
const OBJ_FILE_UNIX: &str = "module.o";

const BUILD_DIR_PREFIX: &str = "build_";

const GENERIC_CPU: &str = "generic";

/// Which CPU to target when emitting object code. `Generic` keeps
/// the legacy reproducibility-first behaviour; `Native` switches to
/// the host CPU + features — which costs portability
/// but unlocks AVX/SSE in tight loops.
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
    context: &Context,
    module: &Module,
    target: &TargetSpec,
    output: &Path,
) -> Result<(), CodegenError> {
    module_to_binary_with_cpu(
        context,
        module,
        target,
        TargetCpu::Generic,
        OptimizationLevel::Default,
        output,
    )
}

/// CPU-aware variant of [`module_to_binary`]. `Compiler` calls this
/// directly so `-O >= 1` can opt into the host CPU + features and
/// hand the user-requested `OptimizationLevel` to LLVM's code-gen
/// scheduler. `OptimizationLevel::Default` matches the legacy
/// behaviour for ad-hoc callers of [`module_to_binary`].
pub fn module_to_binary_with_cpu(
    _context: &Context,
    module: &Module,
    target: &TargetSpec,
    cpu: TargetCpu,
    opt: OptimizationLevel,
    output: &Path,
) -> Result<(), CodegenError> {
    module.set_triple(&inkwell::targets::TargetTriple::create(target.triple()));

    // Wrap the scratch dir in a Drop guard so a `?` short-circuit out of
    // `compile_module_to_object` or `link_to_executable` still cleans up.
    let scratch = TempBuildDir::new()?;
    let obj_file = scratch.path().join(if target.is_windows() {
        OBJ_FILE_WINDOWS
    } else {
        OBJ_FILE_UNIX
    });

    compile_module_to_object(module, &obj_file, cpu, opt)?;
    link_to_executable(target, scratch.path(), &obj_file, output)?;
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
    let memory_buffer = MemoryBuffer::create_from_memory_range(ir.as_bytes(), "module");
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
) -> Result<(), CodegenError> {
    write_module_to_file(module, obj_file, FileType::Object, cpu, opt)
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
) -> Result<(), CodegenError> {
    Target::initialize_all(&InitializationConfig::default());

    let target_triple = module.get_triple();
    let target = Target::from_triple(&target_triple)
        .map_err(|e| emit_err(crate::error::msg::target_lookup_failed(e)))?;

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

    let target_machine = target
        .create_target_machine(
            &target_triple,
            &cpu_name,
            &cpu_features,
            opt,
            RelocMode::PIC,
            CodeModel::Small,
        )
        .ok_or_else(|| emit_err("Failed to create target machine"))?;

    target_machine
        .write_to_file(module, file_type, output)
        .map_err(|e| emit_err(crate::error::msg::emit_object_failed(e)))?;

    Ok(())
}

/// Allocate a per-process scratch directory for object + linker
/// artefacts. PID + nanosecond timestamp so:
///   1. Concurrent `axle` invocations don't fight over the same
///      path (PID disambiguates).
///   2. PID reuse after a crashed earlier build (the Drop-based
///      cleanup didn't run) can't inherit stale object files —
///      the timestamp picks a fresh suffix every time.
/// `create_dir_all` is idempotent on the parent base directory but
/// the per-build leaf dir is unique, so a collision would only
/// happen on identical PID + identical-ns clock — vanishing.
fn create_temp_dir() -> Result<PathBuf, CodegenError> {
    let temp_base = std::env::temp_dir().join(libraries::BUILD_SCRATCH_BASE);
    fs::create_dir_all(&temp_base)
        .map_err(|e| emit_err(crate::error::msg::temp_dir_create_failed(e)))?;

    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let unique_dir = temp_base.join(format!(
        "{}{}_{}",
        BUILD_DIR_PREFIX,
        std::process::id(),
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
        Target::initialize_all(&InitializationConfig::default());
        let name = inkwell::targets::TargetMachine::get_host_cpu_name().to_string();
        assert!(!name.is_empty(), "host CPU name must be non-empty");
    }

    /// `TargetCpu::default()` keeps the generic CPU — an accidental
    /// flip to `Native` would change reproducibility for every
    /// caller of the legacy `module_to_binary` entry point.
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
}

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
// Audit W4.3: scratch dir name lives in `axle_common::abi::libraries`
// so build scripts and codegen share one source of truth.

const GENERIC_CPU: &str = "generic";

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
    module.set_triple(&inkwell::targets::TargetTriple::create(target.triple()));

    let temp_dir = create_temp_dir()?;
    let obj_file = temp_dir.join(if target.is_windows() {
        OBJ_FILE_WINDOWS
    } else {
        OBJ_FILE_UNIX
    });

    compile_module_to_object(module, &obj_file)?;
    link_to_executable(target, &temp_dir, &obj_file, output)?;

    if let Err(e) = fs::remove_dir_all(&temp_dir) {
        eprintln!(
            "Warning: Failed to clean up temporary directory {:?}: {}",
            temp_dir, e
        );
    }
    Ok(())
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
        .map_err(|e| emit_err(format!("Failed to parse LLVM IR: {:?}", e)))?;
    module_to_binary(&context, &module, target, output)
}

fn compile_module_to_object(module: &Module, obj_file: &Path) -> Result<(), CodegenError> {
    Target::initialize_all(&InitializationConfig::default());

    let target_triple = module.get_triple();
    let target = Target::from_triple(&target_triple)
        .map_err(|e| emit_err(format!("Failed to get target: {:?}", e)))?;

    let target_machine = target
        .create_target_machine(
            &target_triple,
            GENERIC_CPU,
            "",
            OptimizationLevel::Default,
            RelocMode::PIC,
            CodeModel::Small,
        )
        .ok_or_else(|| emit_err("Failed to create target machine"))?;

    target_machine
        .write_to_file(module, FileType::Object, obj_file)
        .map_err(|e| emit_err(format!("Failed to emit object file: {:?}", e)))?;

    Ok(())
}

/// Allocate a per-process scratch directory for object + linker
/// artefacts. PID-based so concurrent `axle` invocations don't fight
/// over the same path.
fn create_temp_dir() -> Result<PathBuf, CodegenError> {
    let temp_base = std::env::temp_dir().join(libraries::BUILD_SCRATCH_BASE);
    fs::create_dir_all(&temp_base)
        .map_err(|e| emit_err(format!("Failed to create temp directory: {}", e)))?;

    let unique_dir = temp_base.join(format!("{}{}", BUILD_DIR_PREFIX, std::process::id()));
    fs::create_dir_all(&unique_dir)
        .map_err(|e| emit_err(format!("Failed to create unique temp directory: {}", e)))?;

    Ok(unique_dir)
}

#[cfg(test)]
mod tests {
    use super::*;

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

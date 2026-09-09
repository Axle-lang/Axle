//! Backend invocation — driving a built `TargetMachine` over a module to
//! produce an object or assembly file.
//!
//! One place names `TargetMachine::write_to_file`, and it verifies first. The
//! two belong together because separating them makes the wrong order writable:
//! an unverified module still emits an object, the linker still accepts it, and
//! nothing says so until the program runs. A caller that wants the two costs
//! reported apart gets them in [`EmitTimings`] rather than the freedom to run
//! one without the other.
//!
//! Pure inkwell mechanism — no Axle domain type (R-09). The back-end maps
//! [`BackendError`] onto its own typed diagnostics.

use std::path::Path;
use std::time::{Duration, Instant};

use inkwell::module::Module;
use inkwell::targets::{FileType, TargetMachine};

/// What a module is written out as.
///
/// Named here rather than taken from LLVM because this is the door: a caller
/// states which artefact it wants and never reaches for the backend's own
/// vocabulary to say it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EmitFormat {
    /// A relocatable object, the input to a link.
    Object,
    /// Native assembly text, for a reader rather than a linker.
    Assembly,
}

impl EmitFormat {
    fn to_llvm(self) -> FileType {
        match self {
            EmitFormat::Object => FileType::Object,
            EmitFormat::Assembly => FileType::Assembly,
        }
    }
}

/// Why a module did not reach a file.
///
/// The two are distinct because they are fixed in different places: an invalid
/// module is a defect in whatever assembled it, while a write failure is the
/// machine or the filesystem refusing an otherwise-good module.
#[derive(Debug)]
pub enum BackendError {
    /// `Module::verify` refused the module. Carries LLVM's report.
    InvalidModule(String),
    /// `TargetMachine::write_to_file` failed. Carries LLVM's message.
    WriteFailed(String),
}

/// What [`verify_and_write`] spent, so a caller reporting per-stage cost can
/// attribute the two halves without being able to run them apart.
///
/// They answer different questions: verification walks the module and grows
/// with it, while the write is instruction selection and register allocation.
/// Fused into one number, neither can be read.
#[derive(Debug, Clone, Copy)]
pub struct EmitTimings {
    /// `Module::verify`.
    pub verify: Duration,
    /// `TargetMachine::write_to_file`.
    pub write: Duration,
}

/// Verify `module`, then write it through `machine` as `file_type` at `path`.
///
/// Nothing is written when verification fails, so a refused module leaves no
/// artefact for a later stage to pick up.
///
/// # Errors
/// [`BackendError::InvalidModule`] when the module does not verify;
/// [`BackendError::WriteFailed`] when the machine cannot emit it.
pub fn verify_and_write(
    machine: &TargetMachine,
    module: &Module<'_>,
    format: EmitFormat,
    path: &Path,
) -> Result<EmitTimings, BackendError> {
    let started = Instant::now();
    module
        .verify()
        .map_err(|e| BackendError::InvalidModule(e.to_string()))?;
    let verify = started.elapsed();

    let started = Instant::now();
    machine
        .write_to_file(module, format.to_llvm(), path)
        .map_err(|e| BackendError::WriteFailed(e.to_string()))?;
    Ok(EmitTimings {
        verify,
        write: started.elapsed(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::target::{build_machine, DEFAULT_CODE_MODEL, DEFAULT_RELOC};
    use inkwell::context::Context;
    use inkwell::OptimizationLevel;

    /// A machine for the host, so the test exercises the real backend.
    fn host_machine() -> TargetMachine {
        inkwell::targets::Target::initialize_native(
            &inkwell::targets::InitializationConfig::default(),
        )
        .expect("native target must initialise");
        build_machine(
            &TargetMachine::get_default_triple(),
            "generic",
            "",
            OptimizationLevel::None,
            DEFAULT_RELOC,
            DEFAULT_CODE_MODEL,
        )
        .expect("a machine for the host triple must build")
    }

    fn scratch(name: &str) -> std::path::PathBuf {
        std::env::temp_dir().join(format!(
            "axle_kernel_emit_{}_{}.o",
            std::process::id(),
            name
        ))
    }

    /// The happy path: a valid module reaches disk and both halves are timed.
    #[test]
    fn test_verify_and_write_emits_an_object_for_a_valid_module() {
        let machine = host_machine();
        let ctx = Context::create();
        let module = ctx.create_module("good");
        module.set_triple(&TargetMachine::get_default_triple());
        let f = module.add_function("f", ctx.void_type().fn_type(&[], false), None);
        let entry = ctx.append_basic_block(f, "entry");
        let builder = ctx.create_builder();
        builder.position_at_end(entry);
        builder.build_return(None).expect("return builds");

        let out = scratch("good");
        let _ = std::fs::remove_file(&out);
        let timings = verify_and_write(&machine, &module, EmitFormat::Object, &out)
            .expect("a valid module must emit");
        let written = out.exists();
        let _ = std::fs::remove_file(&out);
        assert!(written, "the object file must exist");
        // The write is instruction selection, register allocation and a file
        // touched — never below a monotonic clock's resolution, so a zero here
        // means the caller was handed the wrong half. `verify` carries no such
        // floor: a two-instruction module can round to zero, and asserting on
        // it would only make this test flaky.
        assert!(
            timings.write > Duration::ZERO,
            "the write's own duration must be reported, not folded into verify's"
        );
    }

    /// The format is honoured, not merely accepted.
    ///
    /// Asserted on the bytes rather than on the call's verdict: both variants
    /// return `Ok`, so a swapped mapping is a build that succeeds and writes
    /// the wrong artefact — a linker fed assembly text, or a reader handed an
    /// object. Assembly is text and starts with a directive; an object does
    /// not.
    #[test]
    fn test_the_format_decides_what_reaches_disk() {
        let machine = host_machine();
        let ctx = Context::create();
        let module = ctx.create_module("fmt");
        module.set_triple(&TargetMachine::get_default_triple());
        let f = module.add_function("f", ctx.void_type().fn_type(&[], false), None);
        let entry = ctx.append_basic_block(f, "entry");
        let builder = ctx.create_builder();
        builder.position_at_end(entry);
        builder.build_return(None).expect("return builds");

        let out = scratch("assembly");
        let _ = std::fs::remove_file(&out);
        verify_and_write(&machine, &module, EmitFormat::Assembly, &out)
            .expect("a valid module must emit as assembly");
        let text = std::fs::read_to_string(&out).expect("assembly is text");
        let _ = std::fs::remove_file(&out);
        assert!(
            text.contains(".text") || text.contains(".section"),
            "assembly carries assembler directives:\n{text}"
        );
    }

    /// An invalid module is refused **and leaves nothing on disk** — the whole
    /// reason verification lives on this side of the write rather than at each
    /// call site, where it can be forgotten.
    #[test]
    fn test_verify_and_write_refuses_an_invalid_module_and_writes_nothing() {
        let machine = host_machine();
        let ctx = Context::create();
        let module = ctx.create_module("bad");
        module.set_triple(&TargetMachine::get_default_triple());
        // An entry block with no terminator: assembles, does not verify.
        let f = module.add_function("f", ctx.void_type().fn_type(&[], false), None);
        let _entry = ctx.append_basic_block(f, "entry");

        let out = scratch("bad");
        let _ = std::fs::remove_file(&out);
        let err = verify_and_write(&machine, &module, EmitFormat::Object, &out)
            .expect_err("an unverifiable module must be refused");
        let written = out.exists();
        let _ = std::fs::remove_file(&out);
        assert!(matches!(err, BackendError::InvalidModule(_)));
        assert!(!written, "a refused module must leave no artefact");
    }
}

//! Backend invocation — driving a built `TargetMachine` over a module to
//! produce an object or assembly file.
//!
//! One place names `TargetMachine::write_to_file`, and it verifies first. The
//! two belong together because separating them makes the wrong order writable:
//! an unverified module still emits an object, the linker still accepts it, and
//! nothing says so until the program runs.
//!
//! A caller that wants the two costs reported apart gets them in
//! [`EmitTimings`] rather than the freedom to run one without the other.
//!
//! Pure inkwell mechanism — no Axle domain type (R-09). The back-end maps
//! [`BackendError`] onto its own typed diagnostics.

use std::path::Path;
use std::time::{Duration, Instant};

use inkwell::targets::FileType;

use super::target::Machine;
use crate::module::ir_module::Module;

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
    fn llvm(self) -> FileType {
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
    /// [`Module::verify`] refused the module. Carries LLVM's report.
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

/// Verify `module`, then write it through `machine` as `format` at `path`.
///
/// Nothing is written when verification fails, so a refused module leaves no
/// artefact for a later stage to pick up.
///
/// # Errors
/// [`BackendError::InvalidModule`] when the module does not verify;
/// [`BackendError::WriteFailed`] when the machine cannot emit it; a write that
/// fails midway can leave a truncated file at `path`, so a caller that keeps
/// artefacts stamps them only after this returns `Ok`.
pub fn verify_and_write(
    machine: &Machine,
    module: &Module<'_>,
    format: EmitFormat,
    path: &Path,
) -> Result<EmitTimings, BackendError> {
    let module = module.llvm();
    let started = Instant::now();
    module
        .verify()
        .map_err(|e| BackendError::InvalidModule(e.to_string()))?;
    let verify = started.elapsed();

    let started = Instant::now();
    machine
        .llvm()
        .write_to_file(module, format.llvm(), path)
        .map_err(|e| BackendError::WriteFailed(e.to_string()))?;
    Ok(EmitTimings {
        verify,
        write: started.elapsed(),
    })
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;
    use std::{env, fs, process};

    use super::*;
    use crate::calls::FnParams;
    use crate::ir::Context;
    use crate::machine::target::{build_machine, host_triple, OptLevel, DEFAULT_RELOC};

    /// A machine for the host, so the test exercises the real backend.
    fn host_machine() -> Machine {
        build_machine(host_triple(), "generic", "", OptLevel::None, DEFAULT_RELOC)
            .expect("a machine for the host triple must build")
    }

    fn scratch(name: &str) -> PathBuf {
        env::temp_dir().join(format!("axle_kernel_emit_{}_{}.o", process::id(), name))
    }

    /// A module holding one `void f()`, pinned to the host, whose body is
    /// emitted only when `terminated` — an entry block without a terminator
    /// assembles and does not verify, which is what the refusal test needs.
    fn host_module<'ctx>(ctx: &'ctx Context, name: &str, terminated: bool) -> Module<'ctx> {
        let module = ctx.open_module(name);
        crate::machine::target::pin_to_triple(&module, host_triple());
        let signature = FnParams::new().fn_type_void(ctx.types());
        let f = module.declare_function("f", signature, None);
        let builder = ctx.open_builder();
        let ir = builder.ir();
        let entry = ir.append_in(f, "entry");
        if terminated {
            ir.position(entry);
            ir.ret(None).expect("the return is emitted");
        }
        module
    }

    /// A path the filesystem cannot create is the write half refusing a good module,
    /// so it is reported as a write failure rather than as a module defect.
    #[test]
    fn test_verify_and_write_reports_an_unwritable_path_as_write_failed() {
        let machine = host_machine();
        let ctx = Context::new();
        let module = host_module(&ctx, "unwritable", true);
        let out = env::temp_dir()
            .join(format!("axle_kernel_emit_{}_absent_dir", process::id()))
            .join("out.o");

        let err = verify_and_write(&machine, &module, EmitFormat::Object, &out)
            .expect_err("a path under a missing directory cannot be written");

        assert!(
            matches!(err, BackendError::WriteFailed(_)),
            "a good module that cannot reach disk is a write failure, got {err:?}"
        );
    }

    /// The refusal carries LLVM's own complaint, because that text is what names the
    /// defect the caller has to fix.
    #[test]
    fn test_verify_and_write_refusal_carries_llvms_own_message() {
        let machine = host_machine();
        let ctx = Context::new();
        let module = host_module(&ctx, "bad_message", false);
        let out = scratch("bad_message");
        let _ = fs::remove_file(&out);

        let err = verify_and_write(&machine, &module, EmitFormat::Object, &out)
            .expect_err("an unverifiable module must be refused");

        assert!(
            matches!(&err, BackendError::InvalidModule(message) if !message.is_empty()),
            "the refusal must carry LLVM's report, got {err:?}"
        );
    }

    /// The happy path: a valid module reaches disk and both halves are timed.
    #[test]
    fn test_verify_and_write_emits_an_object_for_a_valid_module() {
        let machine = host_machine();
        let ctx = Context::new();
        let module = host_module(&ctx, "good", true);

        let out = scratch("good");
        let _ = fs::remove_file(&out);
        let timings = verify_and_write(&machine, &module, EmitFormat::Object, &out)
            .expect("a valid module must emit");
        let written = out.exists();
        let _ = fs::remove_file(&out);
        assert!(written, "the object file must exist");
        // The write is instruction selection, register allocation and a file
        // touched — never below a monotonic clock's resolution, so a zero means
        // the caller was handed the wrong half. `verify` has no such floor.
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
        let ctx = Context::new();
        let module = host_module(&ctx, "fmt", true);

        let out = scratch("assembly");
        let _ = fs::remove_file(&out);
        verify_and_write(&machine, &module, EmitFormat::Assembly, &out)
            .expect("a valid module must emit as assembly");
        let text = fs::read_to_string(&out).expect("assembly is text");
        let _ = fs::remove_file(&out);
        assert!(
            text.contains(".text") || text.contains(".section"),
            "assembly carries assembler directives:
{text}"
        );
    }

    /// An invalid module is refused **and leaves nothing on disk** — the whole
    /// reason verification lives on this side of the write rather than at each
    /// call site, where it can be forgotten.
    #[test]
    fn test_verify_and_write_refuses_an_invalid_module_and_writes_nothing() {
        let machine = host_machine();
        let ctx = Context::new();
        let module = host_module(&ctx, "bad", false);

        let out = scratch("bad");
        let _ = fs::remove_file(&out);
        let err = verify_and_write(&machine, &module, EmitFormat::Object, &out)
            .expect_err("an unverifiable module must be refused");
        let written = out.exists();
        let _ = fs::remove_file(&out);
        assert!(matches!(err, BackendError::InvalidModule(_)));
        assert!(!written, "a refused module must leave no artefact");
    }
}

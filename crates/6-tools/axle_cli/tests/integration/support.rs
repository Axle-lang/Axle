//! Shared helpers for the integration test binary: workspace / path
//! discovery, sample-header parsing (`// EXPECTED_EXIT` / `// EXPECT_ERROR`),
//! the single-sample compile-to-exe helper, analysis-outcome matching,
//! and the real-time `live_log` console stream. The sample harnesses in
//! [`crate::samples`] drive these; nothing here runs a test itself.

use std::fs::{self, File, OpenOptions};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};
use std::{env, process};

use axle_cli::pipeline::{compile_emit_with_opts, AnalysisOutcome, EmitKind, PipelineOptions};
use axle_codegen::{NativeLeaves, OptLevel};

pub(crate) use crate::ir_text::*;
use crate::parallel::PermitGuard;
use crate::scratch::ScratchExe;

pub(crate) fn workspace_root() -> PathBuf {
    // Walk up from this crate's manifest to the ancestor whose Cargo.toml
    // declares `[workspace]`. Depth-agnostic, so it survives the crate's
    // nesting under crates/ (e.g. crates/6-tools/axle_cli) instead of
    // hard-coding a `.parent()` count that a reorganisation silently breaks.
    let mut dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    loop {
        if fs::read_to_string(dir.join("Cargo.toml"))
            .map(|s| s.contains("[workspace]"))
            .unwrap_or(false)
        {
            return dir;
        }
        assert!(
            dir.pop(),
            "workspace root (a Cargo.toml with [workspace]) not found above {}",
            env!("CARGO_MANIFEST_DIR")
        );
    }
}

/// Recursively collect all .axle files from a directory
pub(crate) fn collect_axle_files(dir: &PathBuf) -> Vec<PathBuf> {
    let mut files = vec![];
    if let Ok(entries) = fs::read_dir(dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_file() && path.extension().map(|x| x == "axle").unwrap_or(false) {
                files.push(path);
            } else if path.is_dir() {
                files.extend(collect_axle_files(&path));
            }
        }
    }
    files.sort();
    files
}

/// Extract the optional `// EXPECTED_EXIT: N` header from an Axle
/// source. Samples that set this opt into the build+run pass — the
/// harness compiles them to an executable, runs it, and asserts the
/// exit code matches.
///
/// Returns `None` when the directive is absent **or** when the source
/// carries `// UNIX_ONLY` and the current host is Windows — the
/// sample then participates in the compile-only pass but is skipped
/// for execution (path assumptions like `/tmp/` don't hold on Windows).
/// Normalise a process exit status to the **8-bit POSIX exit code** every
/// `// EXPECTED_EXIT: N` header is written against.
///
/// A `main` returning `589` exits with `589 & 0xFF == 77` on Unix — `wait(2)`
/// carries the status in one byte and `WEXITSTATUS` masks it — while Windows
/// preserves the full 32-bit value and reports `589`. Comparing the raw code
/// therefore makes the *same sample* pass on Linux and fail on Windows, which
/// is what happened to `relational_torture_combined` (589 vs 77) and
/// `relational_interproc_fault_shrinking_loop` (2003 vs 211): both were locked
/// against the masked value, and both are perfectly correct programs.
///
/// Masking here rather than rewriting the samples keeps a sample's contract
/// platform-independent — an exit code IS a byte in the model these samples are
/// written to, and a sample that means to return more than a byte has no
/// portable way to say so. `None` (a signal / timeout) passes through unchanged,
/// since that is "did not exit normally", not a code.
pub(crate) fn normalize_exit_code(code: Option<i32>) -> Option<i32> {
    code.map(|c| c & 0xFF)
}

/// The comment and blank lines a sample opens with: where every header is.
fn header_lines(source: &str) -> impl Iterator<Item = &str> {
    source
        .lines()
        .map(str::trim_start)
        .take_while(|line| line.is_empty() || line.starts_with("//"))
}

/// What each `// <name>: <value>` header of a sample says, in order.
fn header_values<'s>(source: &'s str, name: &'s str) -> impl Iterator<Item = &'s str> {
    header_lines(source)
        .filter_map(move |line| line.strip_prefix("//")?.trim_start().strip_prefix(name))
        .filter_map(|rest| rest.strip_prefix(':'))
        .map(str::trim)
}

/// Extract the `// EXPECTED_EXIT: <code>` header. `None` as well for a
/// `// UNIX_ONLY` sample on Windows, which has nothing to run there.
pub(crate) fn expected_exit_code(source: &str) -> Option<i32> {
    let unix_only = header_lines(source).any(|line| line == "// UNIX_ONLY");
    if unix_only && cfg!(windows) {
        return None;
    }
    header_values(source, "EXPECTED_EXIT").last()?.parse().ok()
}

/// Extract the optional `// EXPECTED_STDERR: <text>` header.
///
/// An exit code alone cannot tell two aborts apart, and the runtime has
/// several that all exit 1 — "count must not be negative", "size overflow",
/// "out of memory". A sample asserting only the code passes when a *different*
/// guard fires, which is how a guard's own sample stops testing it the day a
/// neighbouring guard is added.
///
/// The text is matched as a substring of stderr, so a sample names the part
/// that identifies its guard rather than the whole message.
pub(crate) fn expected_stderr(source: &str) -> Option<String> {
    header_values(source, "EXPECTED_STDERR")
        .next()
        .map(str::to_string)
}

/// Extract the `// EXPECTED_STDOUT: <line>` headers, one per line the program
/// prints, in order. Empty for a sample that declares no output.
///
/// A sample that prints what it computes and returns 0 proves nothing by its exit
/// code: the lines are the assertion.
pub(crate) fn expected_stdout(source: &str) -> Vec<String> {
    header_values(source, "EXPECTED_STDOUT")
        .map(str::to_string)
        .collect()
}

/// Extract the optional `// EXPECT_ERROR: <CODE>` header from an
/// Axle source. The code is a simple identifier (e.g. `E0008`,
/// `E0506`, `LEX`, `PARSE`) compared case-sensitively against the
/// codes the analyser produces — sema codes are matched against
/// `SemanticError::code` (formatted as `E0NNN` via
/// `fmt::Display`); the synthetic codes `LEX` / `PARSE` match a
/// lexer / parser failure regardless of message.
///
/// Tightens the `compile_fail` harness so a regression that flips a
/// sample from one error to another (e.g. a sema-rejection becoming a
/// parse error) breaks the build instead of silently passing the
/// `is_err()` check.
pub(crate) fn expected_error_code(source: &str) -> Option<String> {
    header_values(source, "EXPECT_ERROR")
        .next()
        .map(str::to_string)
}

/// Compile `source` to a fresh executable in a per-sample temp dir and
/// return it as a [`ScratchExe`], which removes the artefact when the
/// caller drops it — including when an assertion panics mid-run.
///
/// The compile + link pipeline is concurrency-safe by construction:
/// LLVM target init is `Once`-guarded, the layout cache is `Mutex`-
/// guarded, the linker runs as a subprocess, and each compile gets a
/// scratch dir keyed by thread id + sequence (`axle_codegen` object
/// emission). Each sample owns a distinct stem-named output dir and the
/// exe carries a PID + nonce suffix, so concurrent workers never collide
/// and a stale orphan handle from a killed run never blocks the link.
pub(crate) fn compile_sample_to_exe(name: &str, source: &str, source_path: &str) -> ScratchExe {
    compile_sample_to_exe_at(name, source, source_path, OptLevel::default())
}

/// [`compile_sample_to_exe`] at a chosen level.
///
/// Separate entry point rather than an argument on the common one: the level is
/// irrelevant to every caller but the floor-equivalence guard, and a positional
/// `OptLevel` on the shared helper would be one more thing each of them has to
/// get right.
pub(crate) fn compile_sample_to_exe_at(
    name: &str,
    source: &str,
    source_path: &str,
    opt: OptLevel,
) -> ScratchExe {
    use axle_cli::pipeline::PipelineOptions;
    compile_sample_to_exe_with(
        name,
        source,
        source_path,
        PipelineOptions {
            opt_level: opt,
            ..PipelineOptions::default()
        },
    )
}

/// A serial number per build in this process — what makes two scratch paths
/// distinct.
///
/// A counter rather than a clock reading, because a clock does not separate
/// two builds that happen within one of its ticks. Four suites walk the whole
/// corpus concurrently in one process, and three of them build at
/// `OptLevel::default()` with no codegen-unit override, so
/// `(stem, opt, units, pid)` is the *same* key for all three: only this serial
/// stands between them. Two builds sharing a path write one file and run each
/// other's binary, which surfaces as an exit code no branch of the sample
/// produces — a divergence that vanishes when the sample is built alone.
static BUILD_SERIAL: AtomicU64 = AtomicU64::new(0);

/// The file name one scratch build takes: the sample, the options that change
/// the artefact, this process, and [`BUILD_SERIAL`].
///
/// The serial is what makes two names different, and it is the whole guarantee:
/// every other component is shared by builds that happen at once.
fn scratch_exe_name(stem: &str, opts: &PipelineOptions) -> String {
    let exe_stem = format!(
        "{}_{:?}_cu{}_{}_{}",
        stem,
        opts.opt_level,
        opts.codegen_units.unwrap_or(0),
        process::id(),
        BUILD_SERIAL.fetch_add(1, Ordering::Relaxed)
    );
    // `.exe` only matters on Windows; on Unix the executable carries no
    // extension.
    if cfg!(windows) {
        format!("{exe_stem}.exe")
    } else {
        exe_stem
    }
}

/// [`compile_sample_to_exe`] with the whole option set chosen by the caller.
///
/// The scratch path is keyed on the options that change the artefact (level and
/// codegen units) plus [`BUILD_SERIAL`], so no two builds share a path —
/// neither one caller compiling a sample two ways, nor two suites compiling it
/// the same way at once.
pub(crate) fn compile_sample_to_exe_with(
    name: &str,
    source: &str,
    source_path: &str,
    opts: PipelineOptions,
) -> ScratchExe {
    use axle_cli::pipeline::compile_to_binary_with_opts;
    let opt = opts.opt_level;
    let stem = Path::new(name)
        .file_stem()
        .unwrap_or_default()
        .to_string_lossy()
        .replace(['/', '\\'], "_");
    let out_dir = env::temp_dir().join("axle_samples_exec").join(&stem);
    let _ = fs::create_dir_all(&out_dir);
    let exe = ScratchExe::new(out_dir.join(scratch_exe_name(&stem, &opts)));
    let out_str = exe.path().to_string_lossy().to_string();
    // The build runs one LLVM context per unit at once, so it takes that many
    // of the pool's heavy threads — see [`crate::parallel`]. Charged here, where
    // the contexts are started, so no caller can forget it and none can hold a
    // permit of its own while asking for these.
    let _build = PermitGuard::weighted(opts.codegen_units.unwrap_or(1));
    compile_to_binary_with_opts(source, source_path, &out_str, opts)
        .unwrap_or_else(|_| panic!("compile_to_binary failed for {} at {:?}", name, opt));
    exe
}

/// Compile `sample` at `opt` to LLVM IR text and return it — the shared
/// engine behind the O1-vs-O3 IR-text guards (`native_ir_inline`,
/// `thread_local_shared_rc`). Writes to a per-`(stem, opt, pid, nonce)`
/// temp file so concurrent callers never collide, reads it back, and
/// removes it.
pub(crate) fn emit_ir(sample: &Path, opt: OptLevel) -> Result<String, String> {
    emit_ir_kind(sample, opt, EmitKind::Llvm)
}

/// The module **as Axle emits it**, before `run_passes` — the same compile as
/// [`emit_ir`] with the LLVM pipeline not yet run.
///
/// Read this, not [`emit_ir`], when the property under test is what codegen
/// *produced* rather than what survives optimisation. Even the `-O1` pipeline
/// runs `mem2reg` / `sroa` / `simplifycfg`, so an instruction emitted in the
/// raw module can be folded away before [`emit_ir`] ever sees it — leaving a
/// guard that passes over exactly the emission it was written to reject.
pub(crate) fn emit_ir_raw(sample: &Path, opt: OptLevel) -> Result<String, String> {
    emit_ir_kind(sample, opt, EmitKind::LlvmRaw)
}

/// [`emit_ir_raw`] with allocator statistics on — the build whose releases
/// recompute the size they free, so a guard can read what a teardown was told
/// to release rather than a constant.
pub(crate) fn emit_ir_raw_alloc_stats(sample: &Path, opt: OptLevel) -> Result<String, String> {
    let opts = PipelineOptions {
        opt_level: opt,
        alloc_stats: true,
        ..Default::default()
    };
    emit_kind_with(sample, EmitKind::LlvmRaw, opts)
}

/// The module as Axle emits it ([`emit_ir_raw`]) for the named CPU, or for the
/// default build when `cpu` is `None`. Naming the CPU keeps the lane widths sema
/// planned the same on every build machine.
pub(crate) fn emit_ir_raw_for_cpu(
    sample: &Path,
    opt: OptLevel,
    cpu: Option<&str>,
) -> Result<String, String> {
    let opts = PipelineOptions {
        opt_level: opt,
        target_cpu: cpu.map(str::to_string),
        ..Default::default()
    };
    emit_kind_with(sample, EmitKind::LlvmRaw, opts)
}

/// Compile `sample` (repository-relative) and return its raw LLVM IR at `opt` —
/// the module **as Axle emitted it**, before `run_passes`.
///
/// Resolving the path and reporting a failed compile against the sample are
/// what every IR guard repeats; a sample that stops compiling must name itself,
/// not the temporary file the emitter wrote to.
pub(crate) fn raw_ir_at(sample: &str, opt: OptLevel) -> String {
    let path = workspace_root().join(sample);
    emit_ir_raw(&path, opt)
        .unwrap_or_else(|e| panic!("{} must compile: {e:?}", Path::new(sample).display()))
}

/// [`raw_ir_at`] at the level the IR guards read by default.
pub(crate) fn raw_ir(sample: &str) -> String {
    raw_ir_at(sample, OptLevel::O1)
}

/// Compile `sample` (repository-relative) and return its LLVM IR at `opt`, after
/// the optimisation pipeline — what the linker would see, as [`raw_ir_at`] is
/// what codegen produced.
pub(crate) fn ir_at(sample: &str, opt: OptLevel) -> String {
    let path = workspace_root().join(sample);
    emit_ir(&path, opt)
        .unwrap_or_else(|e| panic!("{} must compile: {e:?}", Path::new(sample).display()))
}

/// The lowered **HIR** text (`--emit=hir`) — the level at which a sema
/// decision is visible as a decision.
///
/// Read this when the property under test is which statement sema chose to
/// emit, rather than what codegen made of it: a cleanup disposition on a
/// release statement is stated once in the HIR and turns into a loop of
/// runtime calls in the IR, where it is no longer distinguishable from the
/// same calls emitted for a different array.
pub(crate) fn emit_hir(sample: &Path) -> Result<String, String> {
    emit_ir_kind(sample, OptLevel::O1, EmitKind::Hir)
}

/// The target assembly of `sample` at `opt`, compiled for the named CPU —
/// the level at which an instruction-selection guard asks which instruction
/// a lane operation became. Naming the CPU keeps the answer the same on every
/// build machine rather than following whatever the host is.
pub(crate) fn emit_asm_for_cpu(sample: &Path, opt: OptLevel, cpu: &str) -> Result<String, String> {
    let opts = PipelineOptions {
        opt_level: opt,
        target_cpu: Some(cpu.to_string()),
        ..Default::default()
    };
    emit_kind_with(sample, EmitKind::Asm, opts)
}

/// The bounds-check inventory (`--emit=checks`) of `sample` at `opt`: every
/// guard the program keeps, indexed or not, and the refusals filed for each
/// access.
pub(crate) fn emit_checks(sample: &Path, opt: OptLevel) -> Result<String, String> {
    emit_ir_kind(sample, opt, EmitKind::Checks)
}

/// [`emit_ir`] with the runtime's native leaves kept as calls: the module holds
/// only what Axle emitted, so it is the same text on every build host. A folded
/// leaf is IR compiled for the machine that built the compiler.
pub(crate) fn emit_ir_portable(sample: &Path, opt: OptLevel) -> Result<String, String> {
    let opts = PipelineOptions {
        opt_level: opt,
        native_leaves: NativeLeaves::OutOfLine,
        ..Default::default()
    };
    emit_kind_with(sample, EmitKind::Llvm, opts)
}

fn emit_ir_kind(sample: &Path, opt: OptLevel, kind: EmitKind) -> Result<String, String> {
    let opts = PipelineOptions {
        opt_level: opt,
        ..Default::default()
    };
    emit_kind_with(sample, kind, opts)
}

fn emit_kind_with(sample: &Path, kind: EmitKind, opts: PipelineOptions) -> Result<String, String> {
    let opt = opts.opt_level;
    let source =
        fs::read_to_string(sample).map_err(|e| format!("read {}: {e}", sample.display()))?;
    let out_dir = env::temp_dir().join("axle_emit_ir");
    let _ = fs::create_dir_all(&out_dir);
    // The same serial the binary path takes, and for the same reason: two IR
    // guards emitting one sample at one level inside a clock tick wrote the
    // same scratch file and read each other's module.
    let nonce = BUILD_SERIAL.fetch_add(1, Ordering::Relaxed);
    let stem = sample.file_stem().and_then(|s| s.to_str()).unwrap_or("s");
    let out = out_dir.join(format!(
        "{stem}_{opt:?}_{kind:?}_{}_{nonce}.ll",
        process::id()
    ));
    compile_emit_with_opts(
        &source,
        &sample.to_string_lossy(),
        &out.to_string_lossy(),
        kind,
        opts,
    )
    .map_err(|()| format!("{opt:?} emit failed for {}", sample.display()))?;
    let ir = fs::read_to_string(&out).map_err(|e| format!("read IR: {e}"))?;
    let _ = fs::remove_file(&out);
    Ok(ir)
}

/// Match an [`AnalysisOutcome`] against an `EXPECT_ERROR:` code.
/// `LEX` / `PARSE` accept any lex / parse failure; an `E0NNN` code
/// requires a sema failure carrying that exact code.
pub(crate) fn outcome_matches_expected(outcome: &AnalysisOutcome, expected: &str) -> bool {
    match (outcome, expected) {
        (AnalysisOutcome::Lexer(_), "LEX") => true,
        (AnalysisOutcome::Parser(_), "PARSE") => true,
        (AnalysisOutcome::Sema(errs), code) => errs.iter().any(|e| format!("{}", e.code) == code),
        _ => false,
    }
}

/// Render an [`AnalysisOutcome`] for diagnostic logging on
/// mismatch — short summary, no full error bodies, so the test
/// log stays scannable.
pub(crate) fn outcome_summary(outcome: &AnalysisOutcome) -> String {
    match outcome {
        AnalysisOutcome::Passed => "PASSED".into(),
        AnalysisOutcome::Lexer(es) => format!("LEX ({} error[s])", es.len()),
        AnalysisOutcome::Parser(es) => format!("PARSE ({} error[s])", es.len()),
        AnalysisOutcome::Sema(es) => {
            let codes: Vec<String> = es.iter().map(|e| format!("{}", e.code)).collect();
            format!("SEMA codes={:?}", codes)
        }
    }
}

/// Per-file progress for the long-running sample harnesses.
///
/// `cargo test` captures stdout/stderr by default — `eprintln!`
/// only surfaces *after* the test finishes (or never, on success).
/// To make the per-sample names actually scroll in real time
/// without forcing every contributor to remember `-- --nocapture`,
/// write through the OS console device (`CONOUT$` on Windows,
/// `/dev/tty` on Unix), which bypasses cargo's stdio redirection.
/// Falls back to plain `eprintln!` when the device can't be opened
/// (CI runners without a controlling terminal).
///
/// Set `AXLE_TEST_QUIET=1` to suppress the stream entirely.
pub(crate) fn live_log(line: &str) {
    if env::var_os("AXLE_TEST_QUIET").is_some() {
        return;
    }
    use std::io::Write;
    static CON: OnceLock<Mutex<Option<File>>> = OnceLock::new();
    let path = if cfg!(windows) { "CONOUT$" } else { "/dev/tty" };
    let cell = CON.get_or_init(|| Mutex::new(OpenOptions::new().write(true).open(path).ok()));
    if let Ok(mut guard) = cell.lock() {
        if let Some(f) = guard.as_mut() {
            let _ = writeln!(f, "{}", line);
            let _ = f.flush();
            return;
        }
    }
    eprintln!("{}", line);
}

#[cfg(test)]
mod scratch_path_tests {
    use super::*;

    /// Four suites walk the corpus at once in this one process, and three of
    /// them build at `OptLevel::default()` with no codegen-unit override — so
    /// every component of a scratch name but the serial is the same for all
    /// three. When the serial was a clock reading, two builds inside one tick
    /// took one path: they wrote the same file and ran each other's binary,
    /// reported as an exit code no branch of the sample produces.
    ///
    /// A loop rather than one pair, because that is what a clock survives: two
    /// calls separated by a whole compile rarely land in one tick, and a tight
    /// run always does.
    #[test]
    fn test_two_scratch_builds_of_one_sample_never_share_a_path() {
        let opts = PipelineOptions::default();
        let names: std::collections::HashSet<String> =
            (0..64).map(|_| scratch_exe_name("probe", &opts)).collect();
        assert_eq!(
            names.len(),
            64,
            "each build must take its own scratch path; a shared one has two \
             writers and whichever finishes last is what runs"
        );
    }
}

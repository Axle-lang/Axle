//! Integration tests for axle CLI pipeline
//! Tests all sample .axle files organized in tests/samples/ directory

use axle_cli::pipeline::{
    analyze_capturing, compile_emit_with_opts, run_check_pipeline, AnalysisOutcome, EmitKind,
    PipelineOptions,
};
use std::fs;
use std::path::PathBuf;

fn workspace_root() -> PathBuf {
    // CARGO_MANIFEST_DIR is crates/axle_cli, go up two levels to workspace root
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .to_path_buf()
}

/// Recursively collect all .axle files from a directory
fn collect_axle_files(dir: &PathBuf) -> Vec<PathBuf> {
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

// ========== DYNAMIC SAMPLE SCANNER ==========
// Tests all .axle files in tests/samples/ by scanning at runtime

/// Extract the optional `// EXPECTED_EXIT: N` header from an Axle
/// source. Samples that set this opt into the build+run pass — the
/// harness compiles them to an executable, runs it, and asserts the
/// exit code matches.
///
/// Returns `None` when the directive is absent **or** when the source
/// carries `// UNIX_ONLY` and the current host is Windows — the
/// sample then participates in the compile-only pass but is skipped
/// for execution (path assumptions like `/tmp/` don't hold on Windows).
fn expected_exit_code(source: &str) -> Option<i32> {
    let mut unix_only = false;
    let mut exit_code: Option<i32> = None;
    for line in source.lines() {
        let trimmed = line.trim_start();
        if trimmed == "// UNIX_ONLY" {
            unix_only = true;
        } else if let Some(rest) = trimmed.strip_prefix("// EXPECTED_EXIT:") {
            exit_code = rest.trim().parse::<i32>().ok();
        }
        if !(trimmed.is_empty() || trimmed.starts_with("//")) {
            break;
        }
    }
    if unix_only && cfg!(windows) {
        return None;
    }
    exit_code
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
fn expected_error_code(source: &str) -> Option<String> {
    for line in source.lines() {
        let trimmed = line.trim_start();
        if let Some(rest) = trimmed.strip_prefix("// EXPECT_ERROR:") {
            return Some(rest.trim().to_string());
        }
        if !(trimmed.is_empty() || trimmed.starts_with("//")) {
            break;
        }
    }
    None
}

/// Compile `source` to an executable in a per-sample temp dir and
/// return the resulting path. Serialised by `BUILD_LOCK` because
/// `axle_codegen::Compiler` + the in-proc LLD driver share
/// per-process state that corrupts under parallel cargo test workers.
fn compile_sample_to_exe(name: &str, source: &str, source_path: &str) -> std::path::PathBuf {
    use axle_cli::pipeline::compile_to_binary;
    let _guard = BUILD_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let stem = std::path::Path::new(name)
        .file_stem()
        .unwrap_or_default()
        .to_string_lossy()
        .replace(['/', '\\'], "_");
    let out_dir = std::env::temp_dir().join("axle_samples_exec").join(&stem);
    let _ = fs::create_dir_all(&out_dir);
    // `.exe` only matters on Windows; on Unix the executable carries
    // no extension.
    let exe_name = if cfg!(windows) {
        format!("{}.exe", stem)
    } else {
        stem.clone()
    };
    let exe = out_dir.join(exe_name);
    let out_str = exe.to_string_lossy().to_string();
    compile_to_binary(source, source_path, &out_str)
        .unwrap_or_else(|_| panic!("compile_to_binary failed for {}", name));
    exe
}

/// Process-wide lock for build+run tests.
static BUILD_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// Scan `tests/samples/compile_pass/` for samples declaring
/// `// EXPECTED_EXIT: N`. For each, compile + execute + assert the
/// exit code. Keeps end-to-end runtime coverage test-file-driven so
/// new runtime features ship as `.axle` samples rather than extra
/// Rust tests.
#[test]
fn compile_pass_samples_with_expected_exit_run_correctly() {
    use std::process::Command;

    let samples_dir = workspace_root().join("tests/samples/compile_pass");
    let all_files = collect_axle_files(&samples_dir);
    let mut targets = Vec::new();
    for path in all_files {
        let source = fs::read_to_string(&path)
            .unwrap_or_else(|e| panic!("IO error reading {:?}: {}", path, e));
        if let Some(expected) = expected_exit_code(&source) {
            targets.push((path, source, expected));
        }
    }

    let mut checked = 0;
    let mut failures: Vec<String> = Vec::new();
    let total_start = std::time::Instant::now();
    live_log(&format!(
        "[expected_exit] {} sample(s) (compile + run)",
        targets.len()
    ));

    for (path, source, expected) in targets {
        let relative = path.strip_prefix(&samples_dir).unwrap();
        let name = relative.to_string_lossy().to_string();
        let started = std::time::Instant::now();
        let exe = compile_sample_to_exe(&name, &source, &path.to_string_lossy());
        let compile_ms = started.elapsed().as_millis();
        let run_started = std::time::Instant::now();
        // Per-sample watchdog: a deadlocking spawn/await/synchronized
        // sample would freeze the entire test job because
        // `Command::output()` waits forever for the child. Bound the
        // run to RUN_TIMEOUT and surface a typed failure instead.
        const RUN_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(15);
        let mut child = match Command::new(&exe)
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
        {
            Ok(c) => c,
            Err(e) => panic!("failed to spawn {}: {}", exe.display(), e),
        };
        let deadline = run_started + RUN_TIMEOUT;
        let mut timed_out = false;
        loop {
            match child.try_wait() {
                Ok(Some(_)) => break,
                Ok(None) => {
                    if std::time::Instant::now() >= deadline {
                        let _ = child.kill();
                        let _ = child.wait();
                        timed_out = true;
                        break;
                    }
                    std::thread::sleep(std::time::Duration::from_millis(50));
                }
                Err(e) => panic!("wait {}: {}", exe.display(), e),
            }
        }
        let (actual, stdout, stderr) = if timed_out {
            (None::<i32>, Vec::new(), Vec::new())
        } else {
            let out = child
                .wait_with_output()
                .unwrap_or_else(|e| panic!("wait_with_output {}: {}", exe.display(), e));
            (out.status.code(), out.stdout, out.stderr)
        };
        let run_ms = run_started.elapsed().as_millis();
        if timed_out {
            live_log(&format!(
                "  FAIL build {:>5} ms | run {:>4} ms | {} (TIMEOUT after {}s)",
                compile_ms,
                run_ms,
                name,
                RUN_TIMEOUT.as_secs(),
            ));
            failures.push(format!(
                "{}: run timeout (>{}s)",
                name,
                RUN_TIMEOUT.as_secs()
            ));
            let _ = fs::remove_file(&exe);
            continue;
        }
        if actual == Some(expected) {
            checked += 1;
            live_log(&format!(
                "  ok build {:>5} ms | run {:>4} ms | {} (exit {})",
                compile_ms, run_ms, name, expected
            ));
        } else {
            live_log(&format!(
                "  FAIL build {:>5} ms | run {:>4} ms | {} (expected {}, got {:?})",
                compile_ms, run_ms, name, expected, actual
            ));
            // Surface the captured output on failure so the user can
            // tell *why* the exit code was wrong without re-running
            // with AXLE_TEST_SHOW_STDOUT.
            if !stdout.is_empty() {
                live_log(&format!(
                    "      stdout: {}",
                    String::from_utf8_lossy(&stdout).trim_end(),
                ));
            }
            if !stderr.is_empty() {
                live_log(&format!(
                    "      stderr: {}",
                    String::from_utf8_lossy(&stderr).trim_end(),
                ));
            }
            failures.push(format!(
                "{}: expected exit {}, got {:?}",
                name, expected, actual
            ));
        }
        let _ = fs::remove_file(&exe);
    }

    live_log(&format!(
        "[expected_exit] {} passed in {} ms",
        checked,
        total_start.elapsed().as_millis()
    ));
    if !failures.is_empty() {
        live_log(&format!("[expected_exit] failed: {:#?}", failures));
    }
    assert!(
        failures.is_empty(),
        "{} sample(s) with EXPECTED_EXIT failed: {:#?}",
        failures.len(),
        failures
    );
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
fn live_log(line: &str) {
    if std::env::var_os("AXLE_TEST_QUIET").is_some() {
        return;
    }
    use std::io::Write;
    static CON: std::sync::OnceLock<std::sync::Mutex<Option<std::fs::File>>> =
        std::sync::OnceLock::new();
    let path = if cfg!(windows) { "CONOUT$" } else { "/dev/tty" };
    let cell = CON.get_or_init(|| {
        std::sync::Mutex::new(std::fs::OpenOptions::new().write(true).open(path).ok())
    });
    if let Ok(mut guard) = cell.lock() {
        if let Some(f) = guard.as_mut() {
            let _ = writeln!(f, "{}", line);
            let _ = f.flush();
            return;
        }
    }
    eprintln!("{}", line);
}

#[test]
fn compile_pass_samples_pass_full_pipeline() {
    let samples_dir = workspace_root().join("tests/samples/compile_pass");

    let mut failures = vec![];
    let mut success_count = 0;

    if !samples_dir.exists() {
        panic!("compile_pass directory not found at: {:?}", samples_dir);
    }

    let files = collect_axle_files(&samples_dir);
    let total_start = std::time::Instant::now();
    live_log(&format!("[compile_pass] {} sample(s)", files.len()));

    for path in files {
        let relative = path.strip_prefix(&samples_dir).unwrap();
        let name = relative.to_string_lossy().to_string();
        let source = fs::read_to_string(&path)
            .unwrap_or_else(|e| panic!("IO error reading {}: {}", name, e));

        let started = std::time::Instant::now();
        let outcome = run_check_pipeline(&source, &name);
        let elapsed_ms = started.elapsed().as_millis();
        if outcome.is_ok() {
            success_count += 1;
            live_log(&format!("  ok {:>5} ms  {}", elapsed_ms, name));
        } else {
            failures.push(name.clone());
            live_log(&format!("  FAIL {:>5} ms  {}", elapsed_ms, name));
        }
    }

    live_log(&format!(
        "[compile_pass] {} passed in {} ms",
        success_count,
        total_start.elapsed().as_millis()
    ));
    if !failures.is_empty() {
        live_log(&format!("[compile_pass] failed: {:?}", failures));
    }

    assert!(
        failures.is_empty(),
        "Pipeline failed for {} compile_pass samples: {:?}",
        failures.len(),
        failures
    );
}

/// Match an [`AnalysisOutcome`] against an `EXPECT_ERROR:` code.
/// `LEX` / `PARSE` accept any lex / parse failure; an `E0NNN` code
/// requires a sema failure carrying that exact code.
fn outcome_matches_expected(outcome: &AnalysisOutcome, expected: &str) -> bool {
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
fn outcome_summary(outcome: &AnalysisOutcome) -> String {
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

#[test]
fn compile_fail_samples_fail_as_expected() {
    let samples_dir = workspace_root().join("tests/samples/compile_fail");

    let mut failures = vec![];
    let mut success_count = 0;

    if !samples_dir.exists() {
        panic!("compile_fail directory not found at: {:?}", samples_dir);
    }

    let files = collect_axle_files(&samples_dir);
    let total_start = std::time::Instant::now();
    live_log(&format!("[compile_fail] {} sample(s)", files.len()));

    for path in files {
        let relative = path.strip_prefix(&samples_dir).unwrap();
        let name = relative.to_string_lossy().to_string();
        let source = fs::read_to_string(&path)
            .unwrap_or_else(|e| panic!("IO error reading {}: {}", name, e));

        let started = std::time::Instant::now();
        let outcome = analyze_capturing(&source, &name);
        let elapsed_ms = started.elapsed().as_millis();

        // Two-tier check:
        //  1. Sample MUST fail somewhere in lex / parse / sema —
        //     otherwise the file no longer demonstrates what it
        //     claims to.
        //  2. If the sample carries a `// EXPECT_ERROR: <code>`
        //     header, the failure MUST match that code. Without
        //     the header we fall back to the legacy "any error"
        //     check so already-existing samples keep passing
        //     until annotated.
        let expected = expected_error_code(&source);
        let passed_check = match (&outcome, &expected) {
            (AnalysisOutcome::Passed, _) => false,
            (_, Some(code)) => outcome_matches_expected(&outcome, code),
            (_, None) => true,
        };

        if passed_check {
            success_count += 1;
            let label = match expected.as_deref() {
                Some(code) => format!("expected {}", code),
                None => "any error (no EXPECT_ERROR header)".into(),
            };
            live_log(&format!("  ok {:>5} ms  {} ({})", elapsed_ms, name, label));
        } else {
            let detail = match expected.as_deref() {
                Some(code) => format!("expected {}, got {}", code, outcome_summary(&outcome)),
                None => "should have failed but passed".into(),
            };
            failures.push(format!("{}: {}", name, detail));
            live_log(&format!(
                "  FAIL {:>5} ms  {} ({})",
                elapsed_ms, name, detail
            ));
        }
    }

    live_log(&format!(
        "[compile_fail] {} correctly failed in {} ms",
        success_count,
        total_start.elapsed().as_millis()
    ));
    if !failures.is_empty() {
        live_log(&format!("[compile_fail] failures: {:#?}", failures));
    }

    assert!(
        failures.is_empty(),
        "compile_fail samples failed expectations: {:#?}",
        failures
    );
}

// ========== STDLIB USE TESTS ==========

#[test]
fn stdlib_use_file() {
    let source = r#"
use std::io::File;

fn main() : void {
}
"#;
    assert!(
        run_check_pipeline(source, "stdlib_use_file.axle").is_ok(),
        "stdlib File `use` should pass semantic analysis"
    );
}

#[test]
fn stdlib_use_atomic_integer() {
    let source = r#"
use std::concurrent::AtomicI32;

fn main() : void {
}
"#;
    assert!(
        run_check_pipeline(source, "stdlib_use_atomic.axle").is_ok(),
        "stdlib AtomicI32 `use` should pass semantic analysis"
    );
}

#[test]
fn stdlib_multiple_uses() {
    let source = r#"
use std::io::File;
use std::net::HttpClient;
use std::concurrent::AtomicI32;

fn helper() : void {
}

fn main() : void {
    helper();
}
"#;
    assert!(
        run_check_pipeline(source, "stdlib_multiple_uses.axle").is_ok(),
        "multiple stdlib `use` directives should pass semantic analysis"
    );
}

// =================== workspace (multi-crate) test ===================

/// A `bin` crate that `use`s a `pub fn` from a path-dependency `lib`
/// crate must build, link, and run to the dependency's result — proving
/// the whole multi-crate chain (workspace graph → per-crate sema →
/// crate-symbol mangling → link).
#[test]
fn workspace_bin_calls_lib_pub_fn_and_runs() {
    use std::process::Command;

    let base = workspace_root()
        .join("target")
        .join(format!("it_ws_{}", std::process::id()));
    let _ = fs::remove_dir_all(&base);
    let lib_src = base.join("mathx").join("src");
    fs::create_dir_all(&lib_src).unwrap();
    fs::write(
        base.join("mathx").join("axle.toml"),
        "[package]\nname = \"mathx\"\nkind = \"lib\"\n",
    )
    .unwrap();
    fs::write(
        lib_src.join("lib.axle"),
        "pub fn triple(x : i32) : i32 { return x * 3; }\n",
    )
    .unwrap();
    let app = base.join("app");
    let app_src = app.join("src");
    fs::create_dir_all(&app_src).unwrap();
    fs::write(
        app.join("axle.toml"),
        "[package]\nname = \"app\"\n\n[dependencies]\nmathx = { path = \"../mathx\" }\n",
    )
    .unwrap();
    fs::write(
        app_src.join("main.axle"),
        "use mathx::triple;\nfn main() : i32 { return triple(7); }\n",
    )
    .unwrap();

    let ws = axle_cli::project::load_workspace(&app).expect("load workspace");
    assert_eq!(ws.crates.len(), 2, "lib + bin");
    let sources = axle_cli::project::resolve_workspace(&ws).expect("resolve workspace");
    // The output binary must not collide with the `app` crate directory,
    // or the linker cannot open it for writing.
    let exe = base.join(if cfg!(windows) {
        "app_bin.exe"
    } else {
        "app_bin"
    });

    {
        // Serialise the link step with the other build+run tests.
        let _guard = BUILD_LOCK.lock().unwrap();
        axle_cli::pipeline::compile_workspace_emit(
            &sources,
            ws.root,
            &exe.to_string_lossy(),
            EmitKind::Binary,
            &PipelineOptions::default(),
        )
        .expect("workspace build should succeed");
    }

    let out = Command::new(&exe).output().expect("run workspace binary");
    assert_eq!(
        out.status.code(),
        Some(21),
        "triple(7) should exit 21; stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let _ = fs::remove_dir_all(&base);
}

// =================== `--emit` flag tests ===================

const TRIVIAL_SOURCE: &str = r#"
fn main() : i32 {
    return 0;
}
"#;

#[test]
fn emit_llvm_writes_textual_ir() {
    let dir = std::env::temp_dir().join("axle_emit_llvm");
    let _ = fs::create_dir_all(&dir);
    let out = dir.join("trivial.ll");
    let out_str = out.to_string_lossy().to_string();
    compile_emit_with_opts(
        TRIVIAL_SOURCE,
        "trivial.axle",
        &out_str,
        EmitKind::Llvm,
        PipelineOptions::default(),
    )
    .expect("--emit=llvm must succeed for a trivial program");
    let body = fs::read_to_string(&out).expect("emitted .ll must be readable");
    assert!(
        body.contains("define"),
        "textual IR must contain `define`; got:\n{}",
        body
    );
    assert!(body.contains("@main"), "textual IR must reference @main");
    let _ = fs::remove_file(&out);
}

#[test]
fn emit_bitcode_writes_bitcode_magic() {
    let dir = std::env::temp_dir().join("axle_emit_bc");
    let _ = fs::create_dir_all(&dir);
    let out = dir.join("trivial.bc");
    let out_str = out.to_string_lossy().to_string();
    compile_emit_with_opts(
        TRIVIAL_SOURCE,
        "trivial.axle",
        &out_str,
        EmitKind::Bitcode,
        PipelineOptions::default(),
    )
    .expect("--emit=bitcode must succeed for a trivial program");
    let bytes = fs::read(&out).expect("emitted .bc must be readable");
    assert!(bytes.len() > 4, "bitcode must be more than 4 bytes");
    assert_eq!(
        &bytes[..4],
        &[0x42, 0x43, 0xC0, 0xDE],
        "bitcode must start with LLVM bitcode magic"
    );
    let _ = fs::remove_file(&out);
}

/// A class whose constructor assigns every field at the top level
/// should not emit a `memset 0` before the ctor invocation. The
/// redundant zero-init was costing `sizeof(T)` writes per
/// `new T(...)` and polluting L1.
///
/// Verified at the IR layer because the optimisation runs in
/// codegen — running the binary wouldn't observe the difference.
#[test]
fn full_init_ctor_skips_memset() {
    let source = r#"
class Point {
    x: i32,
    y: i32,

    constructor(a: i32, b: i32) {
        this.x = a
        this.y = b
    }
}

fn main() {
    let p : Point = new Point(1, 2)
    Console.println(p.x)
}
"#;
    let dir = std::env::temp_dir().join("axle_full_init_ctor");
    let _ = fs::create_dir_all(&dir);
    let out = dir.join("point.ll");
    let out_str = out.to_string_lossy().to_string();
    compile_emit_with_opts(
        source,
        "point.axle",
        &out_str,
        EmitKind::Llvm,
        PipelineOptions::default(),
    )
    .expect("--emit=llvm must succeed");
    let body = fs::read_to_string(&out).expect("emitted .ll must be readable");
    // The Point ctor writes every field — no memset should land
    // before the call. Any `llvm.memset` in the body would be a
    // regression.
    assert!(
        !body.contains("llvm.memset"),
        "full-init ctor should not emit memset; IR was:\n{}",
        body
    );
    let _ = fs::remove_file(&out);
}

#[test]
fn emit_hir_writes_debug_dump() {
    let dir = std::env::temp_dir().join("axle_emit_hir");
    let _ = fs::create_dir_all(&dir);
    let out = dir.join("trivial.hir");
    let out_str = out.to_string_lossy().to_string();
    compile_emit_with_opts(
        TRIVIAL_SOURCE,
        "trivial.axle",
        &out_str,
        EmitKind::Hir,
        PipelineOptions::default(),
    )
    .expect("--emit=hir must succeed for a trivial program");
    let body = fs::read_to_string(&out).expect("emitted .hir must be readable");
    assert!(
        body.starts_with("hir_program {"),
        "HIR dump must open with the pretty-printer skeleton; got:\n{}",
        body
    );
    assert!(
        body.contains("main"),
        "HIR dump must reference the user `main` function; got:\n{}",
        body
    );
}

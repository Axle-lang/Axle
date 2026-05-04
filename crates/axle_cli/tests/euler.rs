//! Behavioural tests for `tests/samples/problems/`.
//!
//! Each `.axle` listed in `solutions.txt` is compiled to a fresh exe
//! and executed; its trimmed stdout must match the expected answer
//! verbatim. Designed to surface end-to-end regressions that exit-code
//! tests can't catch — wrong loop bounds, off-by-one widening, broken
//! string `+ int` concat, etc.
//!
//! Run with `cargo test -p axle_cli --test euler -- --nocapture
//! --test-threads=1` to see per-problem timings live. Set
//! `AXLE_TEST_QUIET=1` to suppress the per-problem stream.

#![cfg(target_os = "windows")]

use axle_cli::pipeline::compile_to_binary;
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

fn workspace_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .to_path_buf()
}

fn problems_dir() -> PathBuf {
    workspace_root().join("tests/samples/problems")
}

/// Process-wide lock — `axle_codegen::Compiler` and the in-proc LLD
/// driver share per-process state that corrupts under parallel cargo
/// test workers.
static BUILD_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn live_log(line: &str) {
    if std::env::var_os("AXLE_TEST_QUIET").is_none() {
        eprintln!("{}", line);
    }
}

/// Parse `solutions.txt` lines of the form `key = value`. `\n` inside
/// the value is decoded so multi-line expected outputs round-trip.
fn parse_solutions(text: &str) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    for raw in text.lines() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let Some((key, val)) = line.split_once('=') else {
            panic!("malformed solutions.txt entry: {:?}", raw);
        };
        let key = key.trim().to_string();
        let val = val.trim().replace("\\n", "\n");
        if out.insert(key.clone(), val).is_some() {
            panic!("duplicate solutions.txt entry: {}", key);
        }
    }
    out
}

/// Walk the problems tree, returning every `<theme>/<name>` (no
/// extension) found on disk so we can cross-check it against
/// `solutions.txt`.
fn discover_problem_keys(root: &Path) -> Vec<String> {
    let mut keys = Vec::new();
    walk(root, root, &mut keys);
    keys.sort();
    keys
}

fn walk(root: &Path, dir: &Path, out: &mut Vec<String>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            walk(root, &path, out);
        } else if path.extension().map(|e| e == "axle").unwrap_or(false) {
            let rel = path.strip_prefix(root).unwrap();
            let mut key = rel.with_extension("").to_string_lossy().to_string();
            // Normalise Windows backslashes to the canonical "/" form
            // used in solutions.txt.
            key = key.replace('\\', "/");
            out.push(key);
        }
    }
}

/// Per-problem run watchdog. A buggy compiled binary that loops
/// forever (sema fold dropping a counter increment, codegen emitting
/// `ret i8 0` from a non-Unit fn the OS then misreads, …) used to
/// hang the entire test job. Anything correct in this suite finishes
/// in well under a second; 10s is a generous buffer.
const RUN_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(10);

/// Best-effort kill of any leftover process holding `exe` open from
/// a previous test run that was killed mid-execution (Ctrl-C, IDE
/// stop, …). Without this, lld-link refuses to overwrite the file
/// during the next compile and the test fails with a misleading
/// "permission denied" error. Windows-only path via `taskkill /F /IM`.
fn kill_stale_proc(exe: &Path) {
    if let Some(name) = exe.file_name().and_then(|n| n.to_str()) {
        let _ = Command::new("taskkill").args(["/F", "/IM", name]).output(); // ignore failure: typical case is "process not found"
    }
}

/// Compile + run a single problem. Returns `(stdout_trimmed, build_ms,
/// run_ms)`; on compile error the Result is Err(error_summary).
fn build_and_run(key: &str) -> Result<(String, u128, u128), String> {
    let _guard = BUILD_LOCK.lock().unwrap_or_else(|e| e.into_inner());

    let src_path = problems_dir().join(format!("{}.axle", key));
    let source =
        fs::read_to_string(&src_path).map_err(|e| format!("read {}: {}", src_path.display(), e))?;

    let stem = key.replace('/', "_");
    let out_dir = std::env::temp_dir().join("axle_problems").join(&stem);
    let _ = fs::create_dir_all(&out_dir);
    let exe = out_dir.join(format!("{}.exe", stem));

    // Pre-compile cleanup: if an earlier run was killed mid-execution
    // the exe may still be running and lock the file against overwrite.
    kill_stale_proc(&exe);

    let build_started = std::time::Instant::now();
    compile_to_binary(&source, &src_path.to_string_lossy(), &exe.to_string_lossy())
        .map_err(|()| format!("compile_to_binary failed for {}", key))?;
    let build_ms = build_started.elapsed().as_millis();

    let run_started = std::time::Instant::now();
    let mut child = Command::new(&exe)
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .map_err(|e| format!("spawn {}: {}", exe.display(), e))?;

    // Watchdog: poll exit status every 50 ms up to RUN_TIMEOUT. Kill
    // the child on overrun so the test job doesn't hang forever on a
    // miscompiled infinite-loop binary.
    let deadline = run_started + RUN_TIMEOUT;
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) => {
                if std::time::Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    let _ = fs::remove_file(&exe);
                    return Err(format!(
                        "run timeout after {} s — likely infinite loop in compiled binary",
                        RUN_TIMEOUT.as_secs()
                    ));
                }
                std::thread::sleep(std::time::Duration::from_millis(50));
            }
            Err(e) => {
                let _ = fs::remove_file(&exe);
                return Err(format!("wait {}: {}", exe.display(), e));
            }
        }
    }
    let output = child
        .wait_with_output()
        .map_err(|e| format!("wait_with_output {}: {}", exe.display(), e))?;
    let run_ms = run_started.elapsed().as_millis();

    let stdout = String::from_utf8_lossy(&output.stdout)
        .trim_end()
        .to_string();
    let _ = fs::remove_file(&exe);
    Ok((stdout, build_ms, run_ms))
}

#[derive(Debug)]
struct Failure {
    key: String,
    reason: String,
}

#[test]
fn problems_match_expected_output() {
    let solutions_path = problems_dir().join("solutions.txt");
    let solutions_text = fs::read_to_string(&solutions_path)
        .unwrap_or_else(|e| panic!("read {}: {}", solutions_path.display(), e));
    let expectations = parse_solutions(&solutions_text);

    let on_disk = discover_problem_keys(&problems_dir());

    // Cross-check: every disk file appears in solutions.txt and vice versa.
    let missing_expected: Vec<_> = on_disk
        .iter()
        .filter(|k| !expectations.contains_key(*k))
        .cloned()
        .collect();
    let stale_expected: Vec<_> = expectations
        .keys()
        .filter(|k| !on_disk.contains(k))
        .cloned()
        .collect();
    assert!(
        missing_expected.is_empty(),
        "problems with no entry in solutions.txt: {:?}",
        missing_expected
    );
    assert!(
        stale_expected.is_empty(),
        "solutions.txt entries with no .axle on disk: {:?}",
        stale_expected
    );

    let total_start = std::time::Instant::now();
    live_log(&format!("[problems] {} sample(s)", expectations.len()));

    let mut failures: Vec<Failure> = Vec::new();
    let mut passed = 0u32;

    for (key, expected) in &expectations {
        match build_and_run(key) {
            Ok((stdout, build_ms, run_ms)) => {
                if &stdout == expected {
                    passed += 1;
                    live_log(&format!(
                        "  ✓ build {:>5} ms · run {:>5} ms · {}",
                        build_ms, run_ms, key
                    ));
                } else {
                    live_log(&format!(
                        "  ✗ build {:>5} ms · run {:>5} ms · {} (got {:?}, expected {:?})",
                        build_ms, run_ms, key, stdout, expected
                    ));
                    failures.push(Failure {
                        key: key.clone(),
                        reason: format!(
                            "output mismatch: got {:?}, expected {:?}",
                            stdout, expected
                        ),
                    });
                }
            }
            Err(err) => {
                live_log(&format!("  ✗ {} ({})", key, err));
                failures.push(Failure {
                    key: key.clone(),
                    reason: err,
                });
            }
        }
    }

    live_log(&format!(
        "[problems] {} / {} passed in {} ms",
        passed,
        expectations.len(),
        total_start.elapsed().as_millis()
    ));

    // Baseline: every problem that passes today. The suite is designed
    // to surface compiler gaps (mutable params, `!is` lex shadowing,
    // sized array literals, …) and we want the ones that pass *now* to
    // stay passing forever — but we don't want to fail CI just because
    // the language hasn't shipped a feature yet. Bump this number each
    // time a fix lands and a new problem turns green.
    const PASS_FLOOR: u32 = 31;

    // Strict mode: fail on *any* unexpected failure. Opt-in for the
    // hardening pass once the language ships every feature this suite
    // exercises.
    let strict = std::env::var_os("AXLE_PROBLEMS_STRICT").is_some();

    if strict && !failures.is_empty() {
        let summary: Vec<String> = failures
            .iter()
            .map(|f| format!("{}: {}", f.key, f.reason))
            .collect();
        panic!(
            "STRICT mode: {} of {} problems failed:\n  - {}",
            failures.len(),
            expectations.len(),
            summary.join("\n  - ")
        );
    }

    if passed < PASS_FLOOR {
        let summary: Vec<String> = failures
            .iter()
            .map(|f| format!("{}: {}", f.key, f.reason))
            .collect();
        panic!(
            "Regression: {} problems passed but the baseline is {}. \
             Failing problems:\n  - {}",
            passed,
            PASS_FLOOR,
            summary.join("\n  - ")
        );
    }
}

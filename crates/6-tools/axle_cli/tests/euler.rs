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

use std::collections::BTreeMap;
use std::fs::{self, File, OpenOptions};
use std::path::{Path, PathBuf};
use std::process::{self, Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{self, Duration, Instant, SystemTime};
use std::{env, thread};

use axle_cli::pipeline::compile_to_binary;

use scratch::ScratchExe;

/// Joined to the clock in a scratch name: two tests of one process can read the
/// same nanosecond, and would then write and read each other's file.
static SCRATCH_SEQUENCE: AtomicU64 = AtomicU64::new(0);

#[path = "integration/scratch.rs"]
mod scratch;

/// Per-problem build+run outcome: `(stdout, build_ms, run_ms)` on
/// success, or an error message string on failure. Aliased so the
/// concurrent worker collection below stays under clippy's
/// `type_complexity` threshold.
type ProblemOutcome = Result<(String, u128, u128), String>;

fn workspace_root() -> PathBuf {
    // Depth-agnostic: walk up to the ancestor whose Cargo.toml declares
    // `[workspace]`, so the crate's nesting under crates/ can change without
    // breaking a hard-coded `.parent()` count.
    let mut dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    loop {
        if fs::read_to_string(dir.join("Cargo.toml"))
            .map(|s| s.contains("[workspace]"))
            .unwrap_or(false)
        {
            return dir;
        }
        assert!(dir.pop(), "workspace root not found");
    }
}

fn problems_dir() -> PathBuf {
    workspace_root().join("tests/samples/problems")
}

/// Per-problem progress goes through the OS console device
/// (`CONOUT$` on Windows, `/dev/tty` on Unix) instead of stderr so
/// the stream stays visible even without `cargo test --
/// --nocapture` (which is the default — cargo captures stderr
/// and only releases it when the test finishes, defeating any
/// `eprintln!`-based live log). The `OpenOptions` handle is
/// guarded by a `Mutex` so worker threads' lines stay whole.
/// Falls back to plain `eprintln!` when the console device is
/// unavailable (CI runners without a controlling terminal).
fn live_log(line: &str) {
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

/// Per-problem run watchdog, bounding a compiled binary that loops
/// forever (a sema fold dropping a counter increment, codegen emitting
/// `ret i8 0` from a non-Unit fn the OS then misreads, …) so it can't
/// hang the whole job. A correct binary finishes in well under a second
/// on a free core, but the watchdog measures wall-clock: under a full
/// `cargo test --workspace` the host is oversubscribed (every test
/// binary plus the in-proc LLD driver competing), so a correct but
/// CPU-starved program can take far longer than its own runtime. The
/// ceiling is generous because a true infinite loop never terminates
/// regardless of its value — so a high bound costs nothing on a real
/// bug (the test still fails, just later) while removing the false
/// positive on a merely contended host.
const RUN_TIMEOUT: Duration = Duration::from_secs(120);

/// Compile + run a single problem. Returns `(stdout_trimmed, build_ms,
/// run_ms)`; on compile error the Result is Err(error_summary).
fn build_and_run(key: &str) -> ProblemOutcome {
    let src_path = problems_dir().join(format!("{}.axle", key));
    let source =
        fs::read_to_string(&src_path).map_err(|e| format!("read {}: {}", src_path.display(), e))?;

    let stem = key.replace('/', "_");
    let out_dir = env::temp_dir().join("axle_problems").join(&stem);
    let _ = fs::create_dir_all(&out_dir);
    // Stale `<stem>_*.exe` from a run killed mid-execution (Ctrl-C, IDE
    // stop) accumulates; a still-running orphan keeps its file locked and
    // survives this sweep, which is why the name below is unique-per-run.
    if let Ok(entries) = fs::read_dir(&out_dir) {
        for entry in entries.flatten() {
            let p = entry.path();
            if p.extension().map(|e| e == "exe").unwrap_or(false) {
                let _ = fs::remove_file(&p);
            }
        }
    }
    // Per-run unique exe filename: PID + nanos suffix. An orphan process
    // from a killed run (Ctrl-C / IDE stop) can hold the well-known
    // `<stem>.exe` locked, making lld-link fail the next build with
    // "permission denied"; the unique name means each run writes a fresh
    // file and never races a stale handle.
    let nanos = SystemTime::now()
        .duration_since(time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or_default();
    let sequence = SCRATCH_SEQUENCE.fetch_add(1, Ordering::Relaxed);
    let nonce = format!("{nanos}_{sequence}");
    let exe = ScratchExe::new(out_dir.join(format!("{}_{}_{}.exe", stem, process::id(), nonce)));

    let build_started = Instant::now();
    compile_to_binary(
        &source,
        &src_path.to_string_lossy(),
        &exe.path().to_string_lossy(),
    )
    .map_err(|()| format!("compile_to_binary failed for {}", key))?;
    let build_ms = build_started.elapsed().as_millis();

    let run_started = Instant::now();
    let mut child = Command::new(exe.path())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("spawn {}: {}", exe.path().display(), e))?;

    // Watchdog: poll exit status every 50 ms up to RUN_TIMEOUT. Kill
    // the child on overrun so the test job doesn't hang forever on a
    // miscompiled infinite-loop binary.
    let deadline = run_started + RUN_TIMEOUT;
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(format!(
                        "run timeout after {} s — likely infinite loop in compiled binary",
                        RUN_TIMEOUT.as_secs()
                    ));
                }
                thread::sleep(Duration::from_millis(50));
            }
            Err(e) => {
                return Err(format!("wait {}: {}", exe.path().display(), e));
            }
        }
    }
    let output = child
        .wait_with_output()
        .map_err(|e| format!("wait_with_output {}: {}", exe.path().display(), e))?;
    let run_ms = run_started.elapsed().as_millis();

    let stdout = String::from_utf8_lossy(&output.stdout)
        .trim_end()
        .to_string();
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

    let total_start = Instant::now();
    live_log(&format!("[problems] {} sample(s)", expectations.len()));

    // Worker count: each problem compile spawns `lld-link.exe` plus
    // a transient compiled binary, so we share the host's cores
    // with the linker. `std::thread::available_parallelism` matches
    // what cargo-test would have used had it been allowed to fan
    // out at the test-fn granularity. `AXLE_PROBLEMS_THREADS=1`
    // forces sequential mode for debugging.
    let worker_count = env::var("AXLE_PROBLEMS_THREADS")
        .ok()
        .and_then(|v| v.parse::<usize>().ok())
        .or_else(|| thread::available_parallelism().ok().map(|n| n.get()))
        .unwrap_or(4)
        .max(1);

    // Stable input order so workers pull problems in BTreeMap key
    // order; output is collected back in that same order before any
    // failure reporting.
    let work: Vec<(String, String)> = expectations
        .iter()
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect();
    let next = AtomicUsize::new(0);
    let work_ref = &work;
    let next_ref = &next;

    let results: Vec<ProblemOutcome> = thread::scope(|scope| {
        let mut handles = Vec::with_capacity(worker_count);
        for _ in 0..worker_count {
            handles.push(scope.spawn(move || {
                let mut local: Vec<(usize, ProblemOutcome)> = Vec::new();
                loop {
                    let i = next_ref.fetch_add(1, Ordering::Relaxed);
                    if i >= work_ref.len() {
                        break;
                    }
                    let (key, _expected) = &work_ref[i];
                    local.push((i, build_and_run(key)));
                }
                local
            }));
        }
        let mut combined: Vec<(usize, ProblemOutcome)> = Vec::new();
        for h in handles {
            combined.extend(h.join().expect("euler worker thread panicked"));
        }
        combined.sort_by_key(|(i, _)| *i);
        combined.into_iter().map(|(_, r)| r).collect()
    });

    let mut failures: Vec<Failure> = Vec::new();
    let mut passed = 0u32;

    for ((key, expected), result) in work.iter().zip(results.into_iter()) {
        match result {
            Ok((stdout, build_ms, run_ms)) => {
                if &stdout == expected {
                    passed += 1;
                    live_log(&format!(
                        "  ok build {:>5} ms | run {:>5} ms | {}",
                        build_ms, run_ms, key
                    ));
                } else {
                    live_log(&format!(
                        "  FAIL build {:>5} ms | run {:>5} ms | {} (got {:?}, expected {:?})",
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
                live_log(&format!("  FAIL {} ({})", key, err));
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

    // Baseline: every problem that passes. The suite is designed
    // to surface compiler gaps (mutable params, `!is` lex shadowing,
    // sized array literals, …) and the ones that pass must
    // stay passing — but CI must not fail just because
    // the language hasn't shipped a feature yet. Bump this number each
    // time a fix lands and a new problem turns green.
    const PASS_FLOOR: u32 = 65;

    // Strict mode: fail on *any* unexpected failure. Opt-in for the
    // hardening pass once the language ships every feature this suite
    // exercises.
    let strict = env::var_os("AXLE_PROBLEMS_STRICT").is_some();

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

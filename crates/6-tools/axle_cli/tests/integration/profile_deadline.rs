//! `axle profile` on a program that does not end, driven through the real
//! `axle` executable.
//!
//! This is the failure the command shipped with: `perf record -- prog` was run
//! through `Command::output()`, which returns when the child does. A program
//! with a main loop never gives it that, so `axle profile` printed one line
//! and hung until the user pressed Ctrl-C — having recorded nothing, and
//! having read the `--timeout` it was given into `let _`.
//!
//! Nothing short of running it can show that. A unit test over the supervisor
//! would assert the deadline it was built to honour; only the whole command,
//! on a program with a `while (true)`, answers whether the deadline is
//! reached from the outside. So this drives the binary, and its own assertion
//! is a wall-clock bound: **the command must return well before the harness
//! would have to kill it.**
//!
//! It is also the project path — no input argument at all — because that is
//! the second half of the same report: the command took a required file, and
//! a workspace has no single file to name.

use std::fs;
use std::path::PathBuf;
use std::process::Command;
use std::time::{Duration, Instant};

use crate::support::workspace_root;

/// The cap handed to `--timeout`, in seconds.
const CAP_SECS: u64 = 3;

/// How long the command may take in total before this test calls it hung.
///
/// The cap, plus the compile and the grace period. Generous on purpose: a
/// slow machine must not make this flaky, and the bug it guards against is
/// unbounded — it never returns at all, so any finite bound separates them.
const PATIENCE: Duration = Duration::from_secs(180);

/// A one-crate project whose program never exits.
fn fixture() -> PathBuf {
    let base = workspace_root()
        .join("target")
        .join(format!("it_profile_{}", std::process::id()));
    let _ = fs::remove_dir_all(&base);
    fs::create_dir_all(base.join("src")).expect("src dir");
    fs::write(
        base.join("axle.toml"),
        "[package]\nname = \"spinner\"\nversion = \"0.1.0\"\n",
    )
    .expect("manifest");
    // A main loop with real work in it: a sampler needs something to land on,
    // and a bare `while (true) {}` is a shape LLVM is entitled to reason about.
    fs::write(
        base.join("src").join("main.axle"),
        "fn main() : i32 {\n\
         \x20   let n : i64 = 0;\n\
         \x20   let running : bool = true;\n\
         \x20   while (running) {\n\
         \x20       for (i of 0..2000000) { n = n + ((i * 7) as i64) % 11; }\n\
         \x20   }\n\
         \x20   return (n % 7) as i32;\n\
         }\n",
    )
    .expect("main.axle");
    base
}

#[test]
fn test_profile_of_a_program_that_never_exits_returns_on_its_deadline() {
    let dir = fixture();

    let started = Instant::now();
    let out = Command::new(env!("CARGO_BIN_EXE_axle"))
        .arg("profile")
        .arg("--timeout")
        .arg(CAP_SECS.to_string())
        // -O1 keeps the compile short; what is being tested is the deadline,
        // not the optimiser.
        .args(["-O", "1"])
        .current_dir(&dir)
        .output()
        .expect("run axle profile");
    let elapsed = started.elapsed();

    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        elapsed < PATIENCE,
        "`axle profile` did not return: {elapsed:?}\n{stdout}{stderr}"
    );
    assert!(
        out.status.success(),
        "a run ended by its deadline is not a failed command\n{stdout}{stderr}"
    );

    // The project path: no input was named, so the command had to find the
    // manifest in the working directory.
    assert!(
        stdout.contains("Profiling spinner"),
        "the project's own name should open the report\n{stdout}"
    );
    // And the report itself, which is the thing that used never to arrive.
    assert!(
        stdout.contains("stopped at the --timeout cap"),
        "the deadline should be named as how the run ended\n{stdout}"
    );
    for field in ["wall", "cpu", "peak rss"] {
        assert!(
            stdout.contains(field),
            "the report must carry `{field}` whether or not a sampler ran\n{stdout}"
        );
    }

    let _ = fs::remove_dir_all(&dir);
}

/// The call tree names the functions the program actually ran.
///
/// This is the half a sampler cannot give here: at `-O2` and above the
/// optimiser folds most functions into their callers, so they have no symbol
/// left, and the compiler emits no DWARF. The names come from the compiler
/// instead — stamped into the hooks before a single pass runs — so a frame is
/// named whether or not it survived as a symbol.
///
/// Asserted on a *named* function and not merely on the section's presence: a
/// tree of `fn#7` frames has the same shape and answers nothing, and that is
/// exactly what the first working version produced when the function table
/// was written into a scratch directory that had already been removed.
#[test]
fn test_profile_names_the_functions_in_its_call_tree() {
    let base = workspace_root()
        .join("target")
        .join(format!("it_profile_named_{}", std::process::id()));
    let _ = fs::remove_dir_all(&base);
    fs::create_dir_all(base.join("src")).expect("src dir");
    fs::write(
        base.join("axle.toml"),
        "[package]\nname = \"named\"\nversion = \"0.1.0\"\n",
    )
    .expect("manifest");
    fs::write(
        base.join("src").join("main.axle"),
        "fn hotLoop(k : i32) : i64 {\n         \x20   let t : i64 = 0;\n         \x20   for (i of 0..k) { t = t + ((i * 3) as i64) % 7; }\n         \x20   return t;\n         }\n         fn main() : i32 {\n         \x20   let n : i64 = 0;\n         \x20   for (r of 0..40) { n = n + hotLoop(120000); }\n         \x20   return (n % 3) as i32;\n         }\n",
    )
    .expect("main.axle");

    let out = Command::new(env!("CARGO_BIN_EXE_axle"))
        .arg("profile")
        .arg("--timeout")
        .arg("120")
        .args(["-O", "1"])
        .current_dir(&base)
        .output()
        .expect("run axle profile");
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{stdout}{stderr}");

    // The sampler opens an ETW session, which Windows grants only to an
    // elevated process. Skipped rather than failed: an ordinary developer
    // shell is not elevated and never will be, so a hard assertion here
    // makes the suite red on every machine that runs it the way it is meant
    // to be run, and a gate that is red for everyone is a gate nobody reads.
    //
    // The skip is narrow on purpose. It fires on the profiler's own refusal
    // and on nothing else: a run that produced no tree for any other reason
    // still fails, which is what keeps this from becoming a way for the test
    // to pass by not testing.
    if stdout.contains("NotAnAdmin") {
        eprintln!(
            "test_profile_names_the_functions_in_its_call_tree: SKIPPED, the ETW sampler needs an elevated shell"
        );
        return;
    }

    assert!(
        stdout.contains("where the time went"),
        "an instrumented run must report a call tree\n{stdout}"
    );
    assert!(
        stdout.contains("hotLoop"),
        "the tree must name the function, not its id — the table beside the \
         binary is what carries the name\n{stdout}"
    );
    assert!(
        stdout.contains("main.axle:"),
        "and where it is written\n{stdout}"
    );

    let _ = fs::remove_dir_all(&base);
}

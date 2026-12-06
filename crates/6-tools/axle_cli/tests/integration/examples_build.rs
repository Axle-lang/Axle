//! Every program under `examples/` builds and starts.
//!
//! The examples are the first thing a reader of the repository compiles, and
//! nothing else holds them: the corpus never sees a project directory, so an
//! example can stop compiling after a language change with no test going red.
//! Each one is built through the real executable, then run with no input. A
//! program that loops until it is stopped (a renderer, a game) counts as
//! working while it is still alive after the grace period; one that returns
//! must return zero.
//!
//! An example that polls the keyboard through the Windows C runtime
//! (`_kbhit`, `_getch`) has no implementation of those symbols to link on
//! another host, so it is held to the build only where they exist.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use crate::support::workspace_root;

/// How long a running example is observed before it is stopped and judged alive.
const GRACE_PERIOD: Duration = Duration::from_secs(3);
/// Pause between two checks on a running example.
const POLL_INTERVAL: Duration = Duration::from_millis(50);

/// The project directories of `examples/`, in name order.
fn example_projects() -> Vec<PathBuf> {
    let mut projects: Vec<PathBuf> = fs::read_dir(workspace_root().join("examples"))
        .expect("the examples directory exists")
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.join("axle.toml").is_file())
        .collect();
    projects.sort();
    projects
}

/// The Windows C-runtime console symbols an example may bind: no other host
/// links them.
const WINDOWS_CONSOLE_SYMBOLS: [&str; 2] = ["\"_kbhit\"", "\"_getch\""];

/// Whether any source file under `dir` binds a Windows-only console symbol.
fn binds_windows_console(dir: &Path) -> bool {
    fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.path())
        .any(|path| match path.is_dir() {
            true => binds_windows_console(&path),
            false => fs::read_to_string(&path).is_ok_and(|text| {
                WINDOWS_CONSOLE_SYMBOLS
                    .iter()
                    .any(|symbol| text.contains(symbol))
            }),
        })
}

/// Whether this host can link `project`.
fn builds_on_this_host(project: &Path) -> bool {
    cfg!(windows) || !binds_windows_console(&project.join("src"))
}

/// Builds `project` into `exe`, or says why it did not.
fn build(project: &Path, exe: &Path) -> Result<(), String> {
    let built = Command::new(env!("CARGO_BIN_EXE_axle"))
        .arg("build")
        .arg(project)
        .arg("-o")
        .arg(exe)
        .output()
        .map_err(|e| format!("could not start axle: {e}"))?;
    match built.status.success() {
        true => Ok(()),
        false => Err(format!(
            "axle build failed\n{}\n{}",
            String::from_utf8_lossy(&built.stdout),
            String::from_utf8_lossy(&built.stderr)
        )),
    }
}

/// Runs `exe` with no input: alive after the grace period, or a clean exit.
fn start(exe: &Path) -> Result<(), String> {
    let mut child = Command::new(exe)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("could not start the program: {e}"))?;
    let deadline = Instant::now() + GRACE_PERIOD;
    while Instant::now() < deadline {
        if let Some(status) = child.try_wait().map_err(|e| e.to_string())? {
            return match status.success() {
                true => Ok(()),
                false => Err(format!("the program exited with {status}")),
            };
        }
        thread::sleep(POLL_INTERVAL);
    }
    let _ = child.kill();
    let _ = child.wait();
    Ok(())
}

#[test]
fn test_examples_found_are_not_empty() {
    assert!(
        !example_projects().is_empty(),
        "no project with an axle.toml under examples/: the test below would pass on nothing"
    );
}

#[test]
fn test_windows_console_symbols_are_found_in_the_examples_that_bind_them() {
    let binding: Vec<PathBuf> = example_projects()
        .into_iter()
        .filter(|project| binds_windows_console(&project.join("src")))
        .collect();
    assert!(
        !binding.is_empty(),
        "no example binds a Windows console symbol: the host filter below has nothing to skip"
    );
}

#[test]
fn test_every_example_builds_and_starts() {
    let scratch = workspace_root()
        .join("target")
        .join(format!("it_examples_{}", std::process::id()));
    fs::create_dir_all(&scratch).expect("scratch directory");

    let failures: Vec<String> = example_projects()
        .iter()
        .filter(|project| builds_on_this_host(project))
        .filter_map(|project| {
            let name = project.file_name()?.to_string_lossy().into_owned();
            let exe = scratch.join(if cfg!(windows) {
                format!("{name}.exe")
            } else {
                name.clone()
            });
            build(project, &exe)
                .and_then(|()| start(&exe))
                .err()
                .map(|why| format!("examples/{name}: {why}"))
        })
        .collect();

    let _ = fs::remove_dir_all(&scratch);
    assert!(failures.is_empty(), "{}", failures.join("\n\n"));
}

//! Spawning a child process, and driving it, on raw platform calls.
//!
//! `std::process::Command` answers this question already. What it costs is
//! not the abstraction, it is the **link edge**: the object holding this
//! crate's `extern "C"` entry points names `std::sys::process` as an
//! undefined symbol, the linker pulls `std`'s codegen unit into every
//! compiled Axle program, and the panic hook, the DWARF backtrace reader and
//! the symbol demangler come with it. A staticlib fuses its codegen units
//! into one object, so the pull is all-or-nothing: it stops when the last
//! such edge is gone and not one byte earlier.
//!
//! **The platform lives in `sys_unix` / `sys_windows` and nowhere else**, the
//! shape `axle_runtime::fs_shims` already follows, so
//! `check_platform_cross.sh` can hold the line. What stays here is the policy
//! both halves share: what a stdio disposition means, what an exit status is
//! when the platform has no number for one, and the vocabulary a failure is
//! reported in.
//!
//! Entry: a [`SpawnPlan`] whose strings are borrowed from the builder that
//! accumulated them, for the duration of the call. Exit: either a [`Child`]
//! that owns every descriptor the spawn opened — and closes them on drop —
//! or a [`SpawnRefusal`] naming the step that refused, with nothing left open
//! behind it.

use core::fmt;

#[cfg(unix)]
mod sys_unix;
#[cfg(unix)]
use sys_unix as sys;

#[cfg(windows)]
mod sys_windows;
#[cfg(windows)]
use sys_windows as sys;

#[cfg(not(any(windows, unix)))]
compile_error!(
    "std/sys/process has no child-process spawn for this target — widen the \
     `sys_*` modules beside this one, the way `axle_runtime::os_thread` names \
     its own seam."
);

/// What the child's three standard streams are wired to.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Stdio {
    /// The child writes to the parent's own streams. Nothing is captured, so
    /// `getStdout` / `getStderr` stay empty — which is what `inheritIO()`
    /// promises.
    Inherit,
    /// stdout and stderr are pipes this process drains; stdin is the null
    /// device. A child that reads then sees end-of-file rather than competing
    /// with the parent for a terminal neither of them owns alone.
    Capture,
}

/// Everything a spawn needs, borrowed from the builder that accumulated it.
pub(crate) struct SpawnPlan<'a> {
    /// The program to run. Looked up along `PATH` when it carries no path
    /// separator, which is what `ProcessBuilder`'s contract states.
    pub(crate) command: &'a str,
    /// argv from index 1 on: the command itself is argv[0], supplied by the
    /// seam, so a caller never repeats it.
    pub(crate) args: &'a [String],
    /// Directory the child starts in, or the parent's when absent.
    pub(crate) cwd: Option<&'a str>,
    /// Variables set **on top of** the parent's environment. Empty means
    /// "inherit unchanged", and that is the cheap path on both platforms:
    /// neither has to materialise the parent's table in order to pass it on.
    pub(crate) env: &'a [(String, String)],
    /// Where the child's streams go.
    pub(crate) stdio: Stdio,
}

/// Why a spawn did not happen.
///
/// The two variants stay apart because the fix differs: an unrepresentable
/// argument is the caller's string, an OS refusal is the system's answer
/// about a program that may simply not be there.
#[derive(Debug)]
pub(crate) enum SpawnRefusal {
    /// A command or argument this OS interface cannot carry — an interior NUL
    /// on either platform, text that is not valid UTF-8 on Windows. Refused
    /// rather than cut at the NUL: a truncated argv runs a different command
    /// than the one that was written.
    Unrepresentable(&'static str),
    /// The OS refused a step, and this names which.
    ///
    /// `code` is `errno` on unix and `GetLastError` on Windows: two numbering
    /// schemes behind one field, which is why the message prints the step
    /// beside it rather than the number alone.
    Os {
        /// The call that refused — `"spawn"`, `"pipe"`, `"stdin"`.
        step: &'static str,
        /// The platform's own error number.
        code: i32,
    },
}

impl fmt::Display for SpawnRefusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            SpawnRefusal::Unrepresentable(what) => write!(f, "{} is not representable", what),
            SpawnRefusal::Os { step, code } => write!(f, "{} failed (os error {})", step, code),
        }
    }
}

/// Bytes a child wrote, held until the Axle side reads them.
///
/// Bytes and not `String`: a child's output is whatever it wrote, and the
/// lossy rendering belongs at the boundary that hands it to Axle source, not
/// at the one that read it off a pipe.
#[derive(Default)]
pub(crate) struct Captured {
    /// Everything the child wrote to its standard output.
    pub(crate) stdout: Vec<u8>,
    /// Everything the child wrote to its standard error.
    pub(crate) stderr: Vec<u8>,
}

/// The status reported for a child that ended in a way this ABI has no number
/// for — killed by a signal, or a wait the OS refused to answer.
///
/// `-1` is what the `Process.waitFor` / `exitValue` surface documents, so the
/// constant names the existing contract rather than introducing one.
pub(crate) const NO_STATUS: i32 = -1;

/// Bytes read from a child's pipe in one call.
///
/// A design bound, not a tuning figure: it caps the transient buffer a drain
/// keeps on the stack, and a child that writes more simply takes more turns.
pub(crate) const READ_CHUNK_BYTES: usize = 8192;

/// A live child process, owning every descriptor its spawn opened.
///
/// Dropping it closes them. The child itself is *not* killed on drop — a
/// handle leaving scope is not a reason to terminate a process the program
/// deliberately started — which is why `Process.close()` kills explicitly.
pub(crate) struct Child(sys::Child);

// SAFETY: a `Child` owns a process id plus pipe descriptors (unix) or kernel
// object handles (Windows). Both are process-wide names with no thread
// affinity: waiting on them, reading them and terminating through them are
// valid from any thread of this process. What must not happen is two threads
// using one at the same time, and that is the `Mutex` the handle registry
// wraps this in — not a property of the descriptor.
unsafe impl Send for Child {}

impl Child {
    /// The child's process id, or [`NO_STATUS`] once it has been reaped.
    pub(crate) fn id(&self) -> i64 {
        self.0.id()
    }

    /// Drain what the child wrote into `out`, then block until it exits.
    ///
    /// Draining first is not an optimisation. A pipe holds a bounded amount;
    /// a child that fills one blocks inside `write` and never reaches its own
    /// exit, so a wait that ran first would wait forever. The two pipes are
    /// drained *together*, for the same reason at one remove: reading stdout
    /// to end-of-file while stderr fills deadlocks on whichever stream the
    /// child happens to favour.
    pub(crate) fn wait(&mut self, out: &mut Captured) -> i32 {
        self.0.wait(out)
    }

    /// `true` while the child is still running. Never blocks.
    pub(crate) fn is_running(&mut self) -> bool {
        self.0.is_running()
    }

    /// The means to terminate this child, which outlives the `Child` itself.
    ///
    /// A `wait` owns the child for as long as it blocks, so whoever must be
    /// able to end the process meanwhile holds this instead of the child.
    pub(crate) fn killer(&self) -> Killer {
        Killer(self.0.killer())
    }
}

/// Terminates a child from any thread, whoever holds the [`Child`] and whatever
/// it is doing with it.
///
/// Cloneable: every clone ends the same process. It never names a process other
/// than the one it was made for — a handle on Windows, a pid not yet reaped on
/// unix — so a kill that arrives after the child's end is a no-op, not a signal
/// to whoever took the pid next.
#[derive(Clone)]
pub(crate) struct Killer(sys::Killer);

// SAFETY: a `Killer` is a kernel process handle (Windows) or a pid plus the
// lock that says whether it is still nameable (unix). Terminating through
// either is valid from any thread and concurrently with a wait on the same
// process; the lock orders a unix kill against the reap.
unsafe impl Send for Killer {}
// SAFETY: as above; `kill` takes `&self` and every use is a thread-safe system
// call, so shared references to one `Killer` race on nothing.
unsafe impl Sync for Killer {}

impl Killer {
    /// Terminate the child immediately. A no-op once it has exited.
    pub(crate) fn kill(&self) {
        self.0.kill()
    }
}

/// Start the process `plan` describes.
///
/// On success the child is running and this process owns the parent ends of
/// whatever pipes [`Stdio::Capture`] asked for. On refusal nothing is left
/// open: every descriptor the attempt created is closed before the error
/// returns.
pub(crate) fn spawn(plan: &SpawnPlan<'_>) -> Result<Child, SpawnRefusal> {
    sys::spawn(plan).map(Child)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The shell of the host this test runs on, and the argument that makes
    /// it run one command line.
    fn shell() -> (&'static str, &'static str) {
        #[cfg(windows)]
        {
            ("cmd", "/c")
        }
        #[cfg(unix)]
        {
            ("sh", "-c")
        }
    }

    /// A plan running `script` through that shell, capturing its output.
    fn shell_plan(script: &str) -> (&'static str, Vec<String>) {
        let (cmd, flag) = shell();
        (cmd, vec![flag.to_string(), script.to_string()])
    }

    fn capture<'a>(command: &'a str, args: &'a [String]) -> SpawnPlan<'a> {
        SpawnPlan {
            command,
            args,
            cwd: None,
            env: &[],
            stdio: Stdio::Capture,
        }
    }

    #[test]
    fn test_spawn_missing_binary_reports_an_os_refusal() {
        let args: Vec<String> = Vec::new();
        match spawn(&capture("__no_such_binary_xyz_axle__", &args)) {
            Ok(_) => panic!("a binary that does not exist must not spawn"),
            Err(SpawnRefusal::Os { code, .. }) => {
                assert!(code != 0, "an OS refusal carries the platform's code")
            }
            Err(other) => panic!("expected an OS refusal, got: {}", other),
        }
    }

    #[test]
    fn test_spawn_argument_with_interior_nul_is_refused() {
        let args = vec!["ok\u{0}not-ok".to_string()];
        let (cmd, _) = shell();
        match spawn(&capture(cmd, &args)) {
            Err(SpawnRefusal::Unrepresentable(_)) => {}
            Err(other) => panic!("expected an unrepresentable argument, got: {}", other),
            Ok(_) => panic!("an argument carrying a NUL must not reach the OS cut short"),
        }
    }

    #[test]
    fn test_wait_reports_the_child_exit_status() {
        let (cmd, args) = shell_plan("exit 7");
        let mut child = spawn(&capture(cmd, &args)).expect("the host shell exists");
        let mut out = Captured::default();
        assert_eq!(child.wait(&mut out), 7);
    }

    #[test]
    fn test_captured_stdout_holds_what_the_child_wrote() {
        let (cmd, args) = shell_plan("echo axle-marker");
        let mut child = spawn(&capture(cmd, &args)).expect("the host shell exists");
        let mut out = Captured::default();
        assert_eq!(child.wait(&mut out), 0);
        let text = String::from_utf8_lossy(&out.stdout).into_owned();
        assert!(
            text.contains("axle-marker"),
            "captured stdout was {:?}",
            text
        );
    }

    /// An override is layered onto the parent's table, not substituted for
    /// it: the child must still see everything it inherited.
    #[test]
    fn test_environment_override_is_layered_over_the_parent_table() {
        #[cfg(windows)]
        let script = "echo %AXLE_SPAWN_TEST_VAR%-%PATH:~0,1%";
        #[cfg(unix)]
        let script = "echo $AXLE_SPAWN_TEST_VAR-$(echo $PATH | cut -c1)";
        let (cmd, args) = shell_plan(script);
        let env = vec![("AXLE_SPAWN_TEST_VAR".to_string(), "layered".to_string())];
        let mut child = spawn(&SpawnPlan {
            command: cmd,
            args: &args,
            cwd: None,
            env: &env,
            stdio: Stdio::Capture,
        })
        .expect("the host shell exists");
        let mut out = Captured::default();
        child.wait(&mut out);
        let text = String::from_utf8_lossy(&out.stdout).into_owned();
        assert!(
            text.contains("layered"),
            "the child did not see the override: {:?}",
            text
        );
        assert!(
            !text.contains("layered-\n") && text.trim().len() > "layered-".len(),
            "the child lost the inherited PATH: {:?}",
            text
        );
    }

    #[test]
    fn test_is_running_is_false_after_the_child_has_been_waited_for() {
        let (cmd, args) = shell_plan("exit 0");
        let mut child = spawn(&capture(cmd, &args)).expect("the host shell exists");
        let mut out = Captured::default();
        child.wait(&mut out);
        assert!(!child.is_running());
    }
}

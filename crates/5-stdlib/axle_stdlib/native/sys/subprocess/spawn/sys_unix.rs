//! The unix half of the spawn seam: `posix_spawnp`, and the pipe ends the
//! parent keeps.
//!
//! `posix_spawnp` rather than `fork` + `exec`: the window between those two
//! is a child that shares the parent's address space while running arbitrary
//! library code, and every function reachable in it must be
//! async-signal-safe — a property nothing in this crate's allocator or handle
//! registry claims. `posix_spawnp` reaches the same result with the unsafe
//! window inside libc, and it reports an exec that failed (a program that is
//! not there) back to the caller as its return value rather than as a child
//! that exits 127.
//!
//! Entry: a [`SpawnPlan`] borrowed for the call. Exit: a [`Child`] owning the
//! parent ends of whatever pipes were opened, or a [`SpawnRefusal`] after
//! every descriptor the attempt created has been closed.

mod actions;
mod marshal;

use core::ptr;
use std::ffi::CString;
use std::os::raw::{c_char, c_int};
use std::sync::Arc;

use axle_runtime::sync::Mutex;

use super::{Captured, SpawnPlan, SpawnRefusal, Stdio, NO_STATUS, READ_CHUNK_BYTES};
use actions::{pipe, Fd, FileActions};

/// This thread's `errno`.
///
/// The accessor's *name* is the one part of `errno` that is not portable, so
/// the seam names it once. A family this list does not cover fails to compile
/// on this line rather than reporting a wrong number everywhere.
fn errno() -> c_int {
    #[cfg(any(target_os = "linux", target_os = "android", target_os = "emscripten"))]
    let location = libc::__errno_location;
    #[cfg(any(
        target_vendor = "apple",
        target_os = "freebsd",
        target_os = "dragonfly"
    ))]
    let location = libc::__error;
    #[cfg(any(target_os = "netbsd", target_os = "openbsd"))]
    let location = libc::__errno;
    // SAFETY: the accessor returns a pointer to this thread's `errno`, valid
    // for as long as the thread is, and the read is of a plain `int`.
    unsafe { *location() }
}

/// A stream the drain is reading, so a poll result maps back to the buffer it
/// belongs in.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Stream {
    Out,
    Err,
}

/// What one `read` of a pipe established.
#[derive(PartialEq, Eq)]
enum ReadStep {
    /// Bytes arrived, or the read was interrupted. Poll again.
    More,
    /// The child's end is gone. Stop polling this one.
    Closed,
}

pub(super) struct Child {
    pid: libc::pid_t,
    stdout: Option<Fd>,
    stderr: Option<Fd>,
    /// The exit status once this child has been reaped. `Some` is also what
    /// marks the pid as no longer nameable.
    status: Option<i32>,
    /// Whether the pid has been reaped, for the [`Killer`]s that outlive a wait.
    /// Set in the same critical section as the reap itself.
    reaped: Arc<Mutex<bool>>,
}

/// Terminates a child by signal, for as long as its pid still names it.
///
/// A reaped pid names nothing and may name another process by the time a signal
/// lands. So the reap and the flag that says it happened are one critical
/// section, and a kill reads the flag inside the same one: the child is either
/// unreaped — alive or a zombie, the pid still ours — or the kill does nothing.
#[derive(Clone)]
pub(super) struct Killer {
    pid: libc::pid_t,
    reaped: Arc<Mutex<bool>>,
}

impl Killer {
    pub(super) fn kill(&self) {
        let reaped = self.reaped.lock();
        if *reaped {
            return;
        }
        // SAFETY: the pid belongs to a child of this process that has not been
        // reaped — the flag is read under the lock the reap takes — so the
        // number still names it and cannot have been reused.
        unsafe {
            libc::kill(self.pid, libc::SIGKILL);
        }
    }
}

pub(super) fn spawn(plan: &SpawnPlan<'_>) -> Result<Child, SpawnRefusal> {
    let argv_owned = marshal::argv_strings(plan.command, plan.args)?;
    let mut argv: Vec<*mut c_char> = argv_owned.iter().map(|c| c.as_ptr().cast_mut()).collect();
    argv.push(ptr::null_mut());

    let merged = marshal::merged_env(plan.env)?;
    let mut envp_owned: Vec<*mut c_char> = Vec::new();
    let envp: *const *mut c_char = match &merged {
        Some(vars) => {
            envp_owned.extend(vars.iter().map(|c| c.as_ptr().cast_mut()));
            envp_owned.push(ptr::null_mut());
            envp_owned.as_ptr()
        }
        None => marshal::parent_table(),
    };

    let mut actions = FileActions::new()?;
    let mut captured = None;
    if plan.stdio == Stdio::Capture {
        let (out_read, out_write) = pipe()?;
        let (err_read, err_write) = pipe()?;
        actions.redirect(out_write.raw(), libc::STDOUT_FILENO)?;
        actions.redirect(err_write.raw(), libc::STDERR_FILENO)?;
        actions.open(libc::STDIN_FILENO, "/dev/null", libc::O_RDONLY)?;
        captured = Some((out_read, out_write, err_read, err_write));
    }
    // Held out here rather than inside the `if`: the action list borrows the
    // string until the spawn has run.
    let directory = match plan.cwd {
        Some(path) => {
            Some(CString::new(path).map_err(|_| SpawnRefusal::Unrepresentable("a path"))?)
        }
        None => None,
    };
    if let Some(path) = &directory {
        actions.chdir(path)?;
    }

    let program = match argv_owned.first() {
        Some(command) => command.as_ptr(),
        None => return Err(SpawnRefusal::Unrepresentable("the command")),
    };
    let mut pid: libc::pid_t = 0;
    // SAFETY: every pointer is to a live local that outlives the call — argv
    // and envp are NULL-terminated arrays of NUL-terminated strings, and the
    // action list is initialised. `posix_spawnp` returns its error number
    // rather than setting `errno`.
    let started = unsafe {
        libc::posix_spawnp(
            &mut pid,
            program,
            actions.as_ptr(),
            ptr::null(),
            argv.as_ptr(),
            envp,
        )
    };
    if started != 0 {
        return Err(SpawnRefusal::Os {
            step: "spawn",
            code: started,
        });
    }
    // The write ends are the child's now; the parent drops them here so that
    // it is the only holder left and a read reaches end-of-file when the
    // child exits.
    let (stdout, stderr) = match captured {
        Some((out_read, _out_write, err_read, _err_write)) => (Some(out_read), Some(err_read)),
        None => (None, None),
    };
    Ok(Child {
        pid,
        stdout,
        stderr,
        status: None,
        reaped: Arc::new(Mutex::new(false)),
    })
}

impl Child {
    pub(super) fn id(&self) -> i64 {
        match self.status {
            Some(_) => NO_STATUS as i64,
            None => i64::from(self.pid),
        }
    }

    /// Wait for the child to end without reaping it, then reap. The blocking
    /// half holds no lock, so a [`Killer`] stays free to end the child while this
    /// waits; only the reap, which no longer blocks, is a critical section.
    pub(super) fn wait(&mut self, out: &mut Captured) -> i32 {
        self.drain(out);
        loop {
            if let Some(status) = self.status {
                return status;
            }
            await_exit(self.pid);
            self.reap_if_ended();
        }
    }

    pub(super) fn is_running(&mut self) -> bool {
        self.reap_if_ended();
        self.status.is_none()
    }

    pub(super) fn killer(&self) -> Killer {
        Killer {
            pid: self.pid,
            reaped: Arc::clone(&self.reaped),
        }
    }

    /// Reap the child if it has ended, recording its status and marking the pid
    /// as no longer nameable in one critical section. Never blocks.
    fn reap_if_ended(&mut self) {
        if self.status.is_some() {
            return;
        }
        let mut reaped = self.reaped.lock();
        let mut raw: c_int = 0;
        // SAFETY: `self.pid` is a child of this process that this lock keeps
        // un-reaped by anyone else; `raw` is a live local the call writes the
        // status into, and `WNOHANG` makes the call return at once.
        let ended = unsafe { libc::waitpid(self.pid, &mut raw, libc::WNOHANG) };
        if ended == 0 || (ended < 0 && errno() == libc::EINTR) {
            return;
        }
        *reaped = true;
        self.status = Some(if ended > 0 { exit_code(raw) } else { NO_STATUS });
    }

    /// Read both pipes to end-of-file, alternating between them.
    ///
    /// `poll` and not two sequential reads: a pipe holds a bounded amount, so
    /// reading stdout to the end while stderr fills stops the child inside
    /// `write` and neither stream ever finishes.
    fn drain(&mut self, out: &mut Captured) {
        let mut buf = [0u8; READ_CHUNK_BYTES];
        while self.stdout.is_some() || self.stderr.is_some() {
            let mut slots: Vec<libc::pollfd> = Vec::with_capacity(2);
            let mut streams: Vec<Stream> = Vec::with_capacity(2);
            for (side, stream) in [
                (self.stdout.as_ref(), Stream::Out),
                (self.stderr.as_ref(), Stream::Err),
            ] {
                if let Some(side) = side {
                    slots.push(libc::pollfd {
                        fd: side.raw(),
                        events: libc::POLLIN,
                        revents: 0,
                    });
                    streams.push(stream);
                }
            }
            // SAFETY: `slots` is a live array of exactly `len` initialised
            // `pollfd`s, which is what the count argument declares.
            let ready = unsafe { libc::poll(slots.as_mut_ptr(), slots.len() as libc::nfds_t, -1) };
            if ready < 0 {
                if errno() == libc::EINTR {
                    continue;
                }
                self.stdout = None;
                self.stderr = None;
                return;
            }
            let mut closed_out = false;
            let mut closed_err = false;
            for (slot, stream) in slots.iter().zip(streams.iter()) {
                if slot.revents == 0 {
                    continue;
                }
                let sink = match stream {
                    Stream::Out => &mut out.stdout,
                    Stream::Err => &mut out.stderr,
                };
                if read_once(slot.fd, &mut buf, sink) == ReadStep::Closed {
                    match stream {
                        Stream::Out => closed_out = true,
                        Stream::Err => closed_err = true,
                    }
                }
            }
            if closed_out {
                self.stdout = None;
            }
            if closed_err {
                self.stderr = None;
            }
        }
    }
}

impl Drop for Child {
    /// Reap the child if it has already exited, so a `Process` released
    /// without a `waitFor` leaves no zombie behind.
    ///
    /// A child still *running* is left running: a handle leaving scope is not
    /// a reason to terminate a process the program deliberately started, and
    /// its table entry is reclaimed when this process exits.
    fn drop(&mut self) {
        self.reap_if_ended();
    }
}

/// Block until the child has ended, leaving it unreaped so that its pid still
/// names it while a [`Killer`] may run.
///
/// An error that is not an interruption — nothing to wait for — returns after a
/// pause rather than at once, so the caller's loop cannot spin on it.
#[cfg(any(
    target_os = "linux",
    target_os = "android",
    target_vendor = "apple",
    target_os = "freebsd"
))]
fn await_exit(pid: libc::pid_t) {
    loop {
        // SAFETY: `siginfo_t` is plain data with no invalid bit pattern.
        let mut info: libc::siginfo_t = unsafe { core::mem::zeroed() };
        // SAFETY: `info` is a live local the call writes into; `WNOWAIT` leaves
        // the child waitable, so nothing is reaped here.
        let waited = unsafe {
            libc::waitid(
                libc::P_PID,
                pid as libc::id_t,
                &mut info,
                libc::WEXITED | libc::WNOWAIT,
            )
        };
        if waited == 0 {
            return;
        }
        if errno() != libc::EINTR {
            pause_before_looking_again();
            return;
        }
    }
}

/// The same wait on a platform without `waitid` and `WNOWAIT`: a short pause
/// between two looks, since there is nothing to block on without reaping.
#[cfg(not(any(
    target_os = "linux",
    target_os = "android",
    target_vendor = "apple",
    target_os = "freebsd"
)))]
fn await_exit(_pid: libc::pid_t) {
    pause_before_looking_again();
}

/// A pause between two looks at a child that has not been seen to end.
fn pause_before_looking_again() {
    // SAFETY: `usleep` takes its duration by value.
    unsafe {
        libc::usleep(PAUSE_MICROS);
    }
}

/// The pause of [`pause_before_looking_again`]. A design bound on the latency
/// of a wait on a platform that can only poll.
const PAUSE_MICROS: libc::useconds_t = 1000;

/// One `read` of `fd`, appending whatever arrived to `sink`.
fn read_once(fd: c_int, buf: &mut [u8], sink: &mut Vec<u8>) -> ReadStep {
    // SAFETY: `fd` is open and owned by the `Child` this drain belongs to,
    // and the read is bounded by the live buffer's own length.
    let got = unsafe { libc::read(fd, buf.as_mut_ptr().cast(), buf.len()) };
    if got > 0 {
        if let Some(bytes) = buf.get(..got as usize) {
            sink.extend_from_slice(bytes);
        }
        return ReadStep::More;
    }
    if got == 0 {
        return ReadStep::Closed;
    }
    // An interruption or an empty non-blocking read is not the end of the
    // stream; anything else is, and treating it as the end is what keeps the
    // drain from spinning on a descriptor that will never answer.
    match errno() {
        libc::EINTR | libc::EAGAIN => ReadStep::More,
        _ => ReadStep::Closed,
    }
}

/// The status number a wait produced, or [`NO_STATUS`] when the child ended
/// in a way this ABI has no number for.
///
/// A child killed by a signal is that case: the surface answers `-1` for it,
/// which is what its documented contract says.
fn exit_code(raw: c_int) -> i32 {
    if libc::WIFEXITED(raw) {
        libc::WEXITSTATUS(raw)
    } else {
        NO_STATUS
    }
}

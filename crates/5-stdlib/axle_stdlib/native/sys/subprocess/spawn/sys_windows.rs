//! The Windows half of the spawn seam: `CreateProcessW`, and the pipe ends
//! the parent keeps.
//!
//! Two things here are not the unix shape wearing different names.
//!
//! A child does not receive an argument *vector*: it receives one string and
//! splits it with the C runtime's rule, so the quoting has to be written here
//! and it has to be exactly the rule the callee inverts. That work — and its
//! tests — is [`encode`].
//!
//! And inheritance is per handle rather than per descriptor: a handle marked
//! inheritable reaches the child of *any* `CreateProcessW` made with
//! `bInheritHandles`, so the parent's own end of each pipe has the flag
//! cleared immediately after the pipe is made. A parent end that reached the
//! child would keep the pipe open, and the drain would never see the write
//! side close.
//!
//! Entry: a [`SpawnPlan`] borrowed for the call. Exit: a [`Child`] owning the
//! process handle and the parent ends of the pipes, or a [`SpawnRefusal`]
//! after every handle the attempt opened has been closed.

mod encode;
mod ffi;
mod handles;

use core::ptr;
use core::slice;
use std::os::raw::c_void;
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};

use super::{Captured, SpawnPlan, SpawnRefusal, Stdio, NO_STATUS, READ_CHUNK_BYTES};
use ffi::{
    CreateProcessW, FreeEnvironmentStringsW, GetEnvironmentStringsW, GetExitCodeProcess, Handle,
    PeekNamedPipe, ProcessInformation, ReadFile, Sleep, StartupInfoW, TerminateProcess,
    WaitForSingleObject, CREATE_UNICODE_ENVIRONMENT, INFINITE, STARTF_USESTDHANDLES, WAIT_OBJECT_0,
    WAIT_TIMEOUT,
};
use handles::{last_error, open_null, pipe, Owned};

/// How long the drain waits before looking at the pipes again when neither
/// had anything pending.
///
/// A design bound: the pipes are read with `PeekNamedPipe`, which does not
/// block, so something has to set the pace between two empty looks.
const POLL_MILLIS: u32 = 1;

/// The parent's environment, entry by entry, copied out before the block it
/// was read from is released.
fn parent_environment() -> Vec<Vec<u16>> {
    let mut out: Vec<Vec<u16>> = Vec::new();
    // SAFETY: `GetEnvironmentStringsW` hands back a block of NUL-terminated
    // UTF-16 entries closed by an empty one, owned by the caller until it is
    // freed. Both loops stop at those terminators, so neither read leaves the
    // block, and every entry is copied before the block is released.
    unsafe {
        let block = GetEnvironmentStringsW();
        if block.is_null() {
            return out;
        }
        let mut cursor: *mut u16 = block;
        loop {
            let mut len = 0usize;
            while *cursor.add(len) != 0 {
                len += 1;
            }
            if len == 0 {
                break;
            }
            out.push(slice::from_raw_parts(cursor, len).to_vec());
            cursor = cursor.add(len + 1);
        }
        FreeEnvironmentStringsW(block);
    }
    out
}

pub(super) struct Child {
    /// Shared with every [`Killer`], so the handle outlives a wait that has
    /// finished with the child.
    process: Arc<Owned>,
    pid: u32,
    stdout: Option<Owned>,
    stderr: Option<Owned>,
    /// The exit status once this child has been observed to end. `Some` is
    /// also what marks the pid as no longer nameable.
    status: Option<i32>,
}

/// Serialises the window in which a pipe end is inheritable.
///
/// Inheritance is a property of the **handle**, not of the call: an
/// inheritable handle reaches the child of *any* `CreateProcessW` made with
/// `bInheritHandles`, whichever thread makes it. So while thread A holds its
/// child's stdout write end open — it must, until `CreateProcessW` has
/// duplicated it — a spawn on thread B inherits it too.
///
/// What that costs is not a leak but a hang, and one nothing reports. Child B
/// holds A's write end, so when A exits the pipe still has a writer:
/// `PeekNamedPipe` never reports end of file, the drain spins, and
/// `waitFor()` on A never returns — while holding A's own lock, so
/// `isAlive()` and `destroy()` on it block behind the same wall. A never
/// finishes until B does.
///
/// The window runs from the first `pipe()` to the parent dropping its copies
/// of the child's ends, which is the whole of `spawn`. Serialising it is the
/// cheap answer; the precise one is `PROC_THREAD_ATTRIBUTE_HANDLE_LIST`,
/// which names the handles to inherit instead of taking every marked one, and
/// wants `STARTUPINFOEX` and an attribute list this seam does not otherwise
/// need. Spawning a process is already the expensive thing a program does, so
/// the lock is not on any path that would notice it.
fn spawn_gate() -> MutexGuard<'static, ()> {
    static GATE: OnceLock<Mutex<()>> = OnceLock::new();
    let lock = GATE.get_or_init(|| Mutex::new(()));
    // A spawn that panicked between the two would otherwise refuse every
    // later one; the handles it held are closed by their own `Owned` drops
    // regardless, so there is nothing poisoned to protect.
    lock.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

pub(super) fn spawn(plan: &SpawnPlan<'_>) -> Result<Child, SpawnRefusal> {
    let mut command_line = encode::command_line(plan.command, plan.args)
        .ok_or(SpawnRefusal::Unrepresentable("the command line"))?;
    let directory = match plan.cwd {
        Some(dir) => Some(encode::wide(dir).ok_or(SpawnRefusal::Unrepresentable("a path"))?),
        None => None,
    };
    let mut environment = if plan.env.is_empty() {
        None
    } else {
        Some(
            encode::environment_block(&parent_environment(), plan.env)
                .ok_or(SpawnRefusal::Unrepresentable("an environment entry"))?,
        )
    };

    let mut startup = StartupInfoW::default();
    let mut captured = None;
    // Held until after the spawn: the child's ends must still be open when
    // `CreateProcessW` duplicates them into it.
    let mut null_stdin = None;
    // From here to the parent dropping the child's ends below, no other
    // thread may be inside `CreateProcessW` — see `spawn_gate`.
    let _gate = spawn_gate();
    if plan.stdio == Stdio::Capture {
        let (out_read, out_write) = pipe()?;
        let (err_read, err_write) = pipe()?;
        let null = open_null()?;
        startup.flags = STARTF_USESTDHANDLES;
        startup.std_input = null.raw();
        startup.std_output = out_write.raw();
        startup.std_error = err_write.raw();
        null_stdin = Some(null);
        captured = Some((out_read, out_write, err_read, err_write));
    }

    let mut info = ProcessInformation::default();
    // SAFETY: the command line is a writable NUL-terminated buffer, which is
    // what this call requires — it parses the string in place. Every other
    // pointer is either a live local outliving the call or null, and null is
    // the documented "not supplied" value for each of them. The program is
    // named inside the command line rather than as an application name, which
    // is what makes the lookup search `PATH`.
    let started = unsafe {
        CreateProcessW(
            ptr::null(),
            command_line.as_mut_ptr(),
            ptr::null_mut(),
            ptr::null_mut(),
            1,
            environment
                .as_ref()
                .map_or(0, |_| CREATE_UNICODE_ENVIRONMENT),
            environment
                .as_mut()
                .map_or(ptr::null_mut(), |block| block.as_mut_ptr().cast::<c_void>()),
            directory.as_ref().map_or(ptr::null(), |dir| dir.as_ptr()),
            &startup,
            &mut info,
        )
    };
    drop(null_stdin);
    if started == 0 {
        return Err(SpawnRefusal::Os {
            step: "spawn",
            code: last_error(),
        });
    }
    let process = Owned::new(info.process).ok_or(SpawnRefusal::Os {
        step: "spawn",
        code: 0,
    })?;
    // Nothing here waits on the child's initial thread, and a handle nobody
    // closes is a leak for as long as this process lives.
    drop(Owned::new(info.thread));
    // The write ends are the child's now; the parent drops them here so that
    // it is the only holder left and the drain reaches end-of-pipe when the
    // child exits.
    let (stdout, stderr) = match captured {
        Some((out_read, _out_write, err_read, _err_write)) => (Some(out_read), Some(err_read)),
        None => (None, None),
    };
    Ok(Child {
        process: Arc::new(process),
        pid: info.process_id,
        stdout,
        stderr,
        status: None,
    })
}

/// Terminates a child through the process handle it shares with the [`Child`].
///
/// A handle names one process for as long as it is open, even after that process
/// has ended, so a kill that comes late reaches nothing: the call fails on a
/// process that is gone, and no other process can take its place.
#[derive(Clone)]
pub(super) struct Killer {
    process: Arc<Owned>,
}

impl Killer {
    pub(super) fn kill(&self) {
        // SAFETY: `self.process` is an open process handle this `Killer` shares
        // ownership of, so the request cannot reach a process this one did not
        // start.
        unsafe {
            TerminateProcess(self.process.raw(), 1);
        }
    }
}

/// A stream the drain is reading, so a pipe result maps back to the buffer it
/// belongs in.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Stream {
    Out,
    Err,
}

/// What one look at a pipe established.
#[derive(PartialEq, Eq)]
enum PumpStep {
    /// Bytes arrived.
    Read,
    /// The pipe is open and empty.
    Idle,
    /// The child's end is gone. Stop looking at this one.
    Closed,
}

impl Child {
    pub(super) fn id(&self) -> i64 {
        match self.status {
            Some(_) => NO_STATUS as i64,
            None => i64::from(self.pid),
        }
    }

    pub(super) fn wait(&mut self, out: &mut Captured) -> i32 {
        self.drain(out);
        if let Some(status) = self.status {
            return status;
        }
        // SAFETY: `self.process` is an open process handle owned by this
        // `Child`; the wait takes its timeout by value.
        let signalled = unsafe { WaitForSingleObject(self.process.raw(), INFINITE) };
        let code = if signalled == WAIT_OBJECT_0 {
            self.exit_code()
        } else {
            NO_STATUS
        };
        self.status = Some(code);
        code
    }

    pub(super) fn is_running(&mut self) -> bool {
        if self.status.is_some() {
            return false;
        }
        // SAFETY: as in `wait`; a zero timeout makes the call return at once.
        let signalled = unsafe { WaitForSingleObject(self.process.raw(), 0) };
        if signalled == WAIT_TIMEOUT {
            return true;
        }
        self.status = Some(if signalled == WAIT_OBJECT_0 {
            self.exit_code()
        } else {
            NO_STATUS
        });
        false
    }

    pub(super) fn killer(&self) -> Killer {
        Killer {
            process: Arc::clone(&self.process),
        }
    }

    /// The status the OS recorded for a process that has ended.
    fn exit_code(&self) -> i32 {
        let mut code: u32 = 0;
        // SAFETY: `self.process` is open, and `code` is a live local the call
        // writes into.
        let read = unsafe { GetExitCodeProcess(self.process.raw(), &mut code) };
        if read == 0 {
            return NO_STATUS;
        }
        exit_status(code)
    }

    /// Read both pipes to end-of-pipe, alternating between them.
    ///
    /// Alternating and not two sequential reads: a pipe holds a bounded
    /// amount, so reading stdout to the end while stderr fills stops the
    /// child inside its own write and neither stream ever finishes.
    fn drain(&mut self, out: &mut Captured) {
        let mut buf = [0u8; READ_CHUNK_BYTES];
        while self.stdout.is_some() || self.stderr.is_some() {
            let mut moved = false;
            let mut closed_out = false;
            let mut closed_err = false;
            for (side, stream) in [
                (self.stdout.as_ref(), Stream::Out),
                (self.stderr.as_ref(), Stream::Err),
            ] {
                let Some(side) = side else { continue };
                let sink = match stream {
                    Stream::Out => &mut out.stdout,
                    Stream::Err => &mut out.stderr,
                };
                match pump(side.raw(), &mut buf, sink) {
                    PumpStep::Read => moved = true,
                    PumpStep::Idle => {}
                    PumpStep::Closed => match stream {
                        Stream::Out => closed_out = true,
                        Stream::Err => closed_err = true,
                    },
                }
            }
            if closed_out {
                self.stdout = None;
            }
            if closed_err {
                self.stderr = None;
            }
            if !moved && (self.stdout.is_some() || self.stderr.is_some()) {
                // Both pipes are open and empty. Waiting on the process
                // instead would not do: a grandchild can hold the write end
                // open past the child's own exit, and the wait would then
                // return at once, every time, forever.
                // SAFETY: `Sleep` takes its duration by value.
                unsafe {
                    Sleep(POLL_MILLIS);
                }
            }
        }
    }
}

/// The status the surface answers for the raw `GetExitCodeProcess` code.
///
/// An NTSTATUS fault code (top bit set) answers `NO_STATUS`, as unix does for a
/// signal death; an ordinary exit code keeps its value.
fn exit_status(code: u32) -> i32 {
    /// The bit every NTSTATUS exception code sets and no ordinary exit code clears.
    const NTSTATUS_EXCEPTION_BIT: u32 = 0x8000_0000;
    if code & NTSTATUS_EXCEPTION_BIT != 0 {
        NO_STATUS
    } else {
        code as i32
    }
}

/// One look at `pipe`, appending whatever was pending to `sink`.
fn pump(pipe: Handle, buf: &mut [u8], sink: &mut Vec<u8>) -> PumpStep {
    let mut available: u32 = 0;
    // SAFETY: `pipe` is an open pipe handle owned by the `Child` this drain
    // belongs to. Every out-parameter this call is handed is either a live
    // local or null, and null is what it documents for the ones a caller may
    // decline to receive.
    let peeked = unsafe {
        PeekNamedPipe(
            pipe,
            ptr::null_mut(),
            0,
            ptr::null_mut(),
            &mut available,
            ptr::null_mut(),
        )
    };
    // The peek fails once the last write end is closed and nothing is left
    // buffered, which is this platform's end-of-pipe.
    if peeked == 0 {
        return PumpStep::Closed;
    }
    if available == 0 {
        return PumpStep::Idle;
    }
    let want = available.min(buf.len() as u32);
    let mut got: u32 = 0;
    // SAFETY: the read is bounded by `want`, which is at most the live
    // buffer's own length; `got` is a live local.
    let read = unsafe { ReadFile(pipe, buf.as_mut_ptr(), want, &mut got, ptr::null_mut()) };
    if read == 0 || got == 0 {
        return PumpStep::Closed;
    }
    if let Some(bytes) = buf.get(..got as usize) {
        sink.extend_from_slice(bytes);
    }
    PumpStep::Read
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An ordinary exit code is reported as written.
    #[test]
    fn test_exit_status_keeps_an_ordinary_exit_code() {
        assert_eq!(exit_status(0), 0);
        assert_eq!(exit_status(1), 1);
        assert_eq!(exit_status(42), 42);
        assert_eq!(exit_status(255), 255);
    }

    /// NTSTATUS exception codes — a fault death — answer `NO_STATUS`, the same
    /// answer unix gives a signal death, rather than a negative `i32`.
    #[test]
    fn test_exit_status_maps_an_ntstatus_exception_to_no_status() {
        // ACCESS_VIOLATION, ILLEGAL_INSTRUCTION, BREAKPOINT.
        for code in [0xC000_0005u32, 0xC000_001Du32, 0x8000_0003u32] {
            assert_eq!(exit_status(code), NO_STATUS, "{code:#010X}");
        }
        // A C `exit(-1)` arrives as an all-ones code; `-1` is what it wrote.
        assert_eq!(exit_status(u32::MAX), NO_STATUS);
    }
}

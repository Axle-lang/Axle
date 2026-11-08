//! The Windows stop request: a named event the supervisor signals.
//!
//! Windows has no signal to ask a process outside the console group to stop,
//! and `TerminateProcess` skips every exit hook, so the supervisor names an
//! event in `AXLE_PROFILE_STOP` and sets it when the deadline passes or the user
//! presses Ctrl-C. A thread of this process blocks on it, so waiting costs
//! nothing until it is signalled.
//!
//! Entry: [`arm`] from [`super::interrupt`], single-threaded. Exit: with the
//! variable unset or the event unopenable nothing is armed and the run ends only
//! through `atexit`; otherwise a writer thread owns the handle.

use core::ffi::c_void;

use crate::profile::dump;
use crate::win32::{self, INFINITE, WAIT_FAILED};

// Declared here rather than in `win32`: only this seam names them.
extern "system" {
    /// A handle to the existing event `name`, or null.
    fn OpenEventA(access: u32, inherit: i32, name: *const libc::c_char) -> *mut c_void;
    /// Install (`add` non-zero) or remove a console control handler.
    fn SetConsoleCtrlHandler(handler: unsafe extern "system" fn(u32) -> i32, add: i32) -> i32;
}

/// A control handler that says every event is handled, so the default one, which
/// ends the process, never runs. Unlike the "ignore Ctrl-C" flag of a null handler,
/// a handler routine is not inherited by the processes this one starts.
unsafe extern "system" fn handled(_event: u32) -> i32 {
    1
}

/// `SYNCHRONIZE`: the right to wait on the event and nothing more.
const SYNCHRONIZE: u32 = 0x0010_0000;

/// Open the supervisor's event, if it named one, and start the thread that waits
/// on it.
///
/// Ctrl-C is answered as handled by this process once the event is open: the
/// console delivers it to every process attached, and the default handler ends
/// this one before the dump is written. The supervisor catches the same Ctrl-C and
/// sets the event instead.
pub(super) fn arm() {
    let event = dump::with_stop_event_name(|name| {
        let name = name?;
        // SAFETY: `name` is NUL-terminated by construction.
        let handle = unsafe { OpenEventA(SYNCHRONIZE, 0, name.as_ptr()) };
        (!handle.is_null()).then_some(handle as usize)
    });
    let Some(event) = event else {
        return;
    };
    // SAFETY: `handled` is a plain `extern "system"` function that touches nothing.
    unsafe {
        SetConsoleCtrlHandler(handled, 1);
    }
    super::spawn_dump_writer(move || {
        // SAFETY: `event` is the handle opened above, kept open for the life of
        // the process.
        let waited = unsafe { win32::WaitForSingleObject(event as *mut c_void, INFINITE) };
        // A refused wait is not a stop request: ending the program on it would
        // kill a run that nobody asked to stop.
        waited != WAIT_FAILED
    });
}

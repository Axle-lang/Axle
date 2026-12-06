//! The Windows half of [`super`]'s platform seam: one vectored handler for the
//! process, and a stack guarantee per thread.
//!
//! The memory manager grows a task's stack on its own — [`crate::stack::block`]
//! lays the stack out as a guarded one and the switch describes it in the TEB —
//! so the handler never grows anything. What it answers is the end of growth:
//! `EXCEPTION_STACK_OVERFLOW`, which the kernel raises once the guard reaches
//! the bottom of the reservation, and an access violation in a task's terminal
//! guard. Both are dispatched on the stack that overflowed, which is why each
//! thread asks for a stack guarantee: the kernel then keeps that many bytes
//! committed below the last guard page for the handler and its diagnostic to
//! run in.

use core::ffi::c_void;
use core::mem;
use core::ptr;
use core::sync::atomic::{AtomicPtr, AtomicU8, Ordering};

use super::{FaultDisposition, FaultReport, FaultResolver};

const EXCEPTION_ACCESS_VIOLATION: u32 = 0xC000_0005;
const EXCEPTION_STACK_OVERFLOW: u32 = 0xC000_00FD;
/// Re-execute the faulting instruction.
const EXCEPTION_CONTINUE_EXECUTION: i32 = -1;
/// Pass the exception to the next handler.
const EXCEPTION_CONTINUE_SEARCH: i32 = 0;

/// Bytes the kernel keeps usable below a stack's last guard page, for the
/// overflow handler and its one-line diagnostic.
///
/// A design bound: shallow, allocation-free code only.
const OVERFLOW_GUARANTEE_BYTES: u32 = 16 * 1024;

/// `EXCEPTION_RECORD`, with `ExceptionInformation` read only past the count
/// the kernel reports.
#[repr(C)]
struct ExceptionRecord {
    code: u32,
    flags: u32,
    record: *mut ExceptionRecord,
    address: *mut c_void,
    number_parameters: u32,
    _alignment: u32,
    information: [usize; 15],
}

/// `EXCEPTION_POINTERS`.
#[repr(C)]
struct ExceptionPointers {
    record: *mut ExceptionRecord,
    context: *mut c_void,
}

extern "system" {
    fn AddVectoredExceptionHandler(
        first: u32,
        handler: unsafe extern "system" fn(*mut ExceptionPointers) -> i32,
    ) -> *mut c_void;
    fn SetThreadStackGuarantee(bytes: *mut u32) -> i32;
}

static RESOLVER: AtomicPtr<()> = AtomicPtr::new(ptr::null_mut());

/// Whether the handler is registered — see the unix arm's twin for the states.
/// A vectored handler registered once per carrier would run once per carrier
/// on every exception in the process.
static INSTALLED: AtomicU8 = AtomicU8::new(INSTALL_NONE);
const INSTALL_NONE: u8 = 0;
const INSTALL_BUSY: u8 = 1;
const INSTALL_DONE: u8 = 2;
const INSTALL_REFUSED: u8 = 3;

unsafe extern "system" fn on_fault(pointers: *mut ExceptionPointers) -> i32 {
    let stored = RESOLVER.load(Ordering::Acquire);
    if stored.is_null() || pointers.is_null() {
        return EXCEPTION_CONTINUE_SEARCH;
    }
    // SAFETY: the kernel filled `pointers` for this exception.
    let record = unsafe { (*pointers).record };
    if record.is_null() {
        return EXCEPTION_CONTINUE_SEARCH;
    }
    // SAFETY: `record` is non-null and the kernel wrote it for this exception.
    let (code, parameters) = unsafe { ((*record).code, (*record).number_parameters) };
    let report = match code {
        EXCEPTION_STACK_OVERFLOW => FaultReport::StackOverflow,
        // `ExceptionInformation[1]` is the address only for an access
        // violation, and only when the kernel reported two parameters.
        // SAFETY: as above; the count was checked before the read.
        EXCEPTION_ACCESS_VIOLATION if parameters >= 2 => {
            FaultReport::Address(unsafe { (*record).information[1] })
        }
        _ => return EXCEPTION_CONTINUE_SEARCH,
    };
    // SAFETY: `set_fault_resolver` publishes a `FaultResolver` with release
    // ordering before it registers this handler, and nothing clears the slot.
    let resolver: FaultResolver = unsafe { mem::transmute(stored) };
    match resolver(report) {
        FaultDisposition::Resume => EXCEPTION_CONTINUE_EXECUTION,
        FaultDisposition::Unhandled => EXCEPTION_CONTINUE_SEARCH,
    }
}

/// Register the handler once for the process; every later call answers what
/// the first one got.
pub(super) fn set_fault_resolver(resolver: FaultResolver) -> bool {
    loop {
        match INSTALLED.compare_exchange(
            INSTALL_NONE,
            INSTALL_BUSY,
            Ordering::AcqRel,
            Ordering::Acquire,
        ) {
            Ok(_) => break,
            Err(INSTALL_DONE) => return true,
            Err(INSTALL_REFUSED) => return false,
            Err(_) => core::hint::spin_loop(),
        }
    }
    // Published only by the call that wins the gate, so a later call with another
    // resolver cannot replace the one the installed handler already reads.
    RESOLVER.store(resolver as *mut (), Ordering::Release);
    // SAFETY: a first-chance vectored handler that stays registered for the
    // life of the process.
    let handle = unsafe { AddVectoredExceptionHandler(1, on_fault) };
    let installed = !handle.is_null();
    INSTALLED.store(
        if installed {
            INSTALL_DONE
        } else {
            INSTALL_REFUSED
        },
        Ordering::Release,
    );
    installed
}

/// Ask the kernel to keep [`OVERFLOW_GUARANTEE_BYTES`] usable below the last
/// guard page of every stack this thread runs on.
///
/// The guarantee lives in the thread's TEB and is not one of the words the
/// switch swaps, so one call covers the thread's own stack and every task stack
/// the thread carries.
pub(super) fn arm_fault_stack() -> bool {
    let mut bytes = OVERFLOW_GUARANTEE_BYTES;
    // SAFETY: `bytes` is live for the call, which writes the previous
    // guarantee back into it.
    unsafe { SetThreadStackGuarantee(&mut bytes) != 0 }
}

/// Nothing to release: the guarantee is a word of the TEB, gone with it.
pub(super) fn disarm_fault_stack() {}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::task::fault::resolve_task_fault;

    /// A resolver distinct from the runtime's, to be refused.
    fn decoy_resolver(_report: FaultReport) -> FaultDisposition {
        FaultDisposition::Unhandled
    }

    /// The first registration is the one the handler keeps: a later call with
    /// another resolver answers the install's verdict without replacing it.
    #[test]
    fn test_set_fault_resolver_keeps_the_first_resolver_after_a_second_call() {
        assert!(set_fault_resolver(resolve_task_fault));
        let first = RESOLVER.load(Ordering::Acquire);

        assert!(set_fault_resolver(decoy_resolver));

        assert_eq!(RESOLVER.load(Ordering::Acquire), first);
    }
}

//! The refusals a program's own call earns as `IllegalStateException`: a wait,
//! join, spawn or lock the program wrote and the runtime cannot honour. One
//! table, so each reason is worded once and every message names the construct
//! the program wrote.
//!
//! Failures of the machinery itself — the IO event loop's orphaned
//! registration, a completion that panicked, an offload worker that died —
//! have no door the program wrote and keep their wording beside the code that
//! raises them (the `messages` module of `coro_scheduler`).
//!
//! A message reads `<door>: <reason>`. The door is the source spelling that
//! reached the runtime — `await`, `.join()`, `spawn` — never the runtime symbol
//! behind it, which the program never wrote: two symbols serve `await`, and one
//! thread launch serves both `Thread::run` and `.run()`, so only the caller
//! knows which construct it is answering for.
//!
//! A leaf above `marshal` and `stackfmt`: every module that refuses names this
//! one, and this one names none of them.
//!
//! A launch that is refused has one more thing to settle than its message: the
//! arguments its caller packed for a worker that will never run.
//! [`LaunchReclaim`] is the caller's own function for giving them back, and
//! [`LaunchReclaim::refuse`] is the one way a launch door refuses, so no door
//! can raise and leave the block behind.
//!
//! Entry: a door and a reason. Exit: the message composed on the stack, or
//! raised on this thread's exception slot.

use core::fmt::Write as _;

use axle_common::lang::exception_name;

use crate::marshal;
use crate::stackfmt::StackStr;

/// The construct the program wrote that reached a refusal.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Door {
    /// `await h`, whichever backing the handle holds.
    Await,
    /// `Future::all(hs)`.
    FutureAll,
    /// `h.timeout(ms)`.
    Timeout,
    /// `t.join()` on a `Thread`.
    Join,
    /// `spawn f(x)`.
    Spawn,
    /// `Thread::run(f, args…)`.
    ThreadRun,
    /// `t.run()` on a `Thread` that `Thread::create` prepared.
    Run,
    /// A call to a machine, which registers its state machine.
    MachineCall,
    /// `synchronized (lock) { … }`.
    Synchronized,
}

impl Door {
    /// The construct as the program spells it.
    pub(crate) const fn spelling(self) -> &'static str {
        match self {
            Door::Await => "await",
            Door::FutureAll => "Future::all",
            Door::Timeout => ".timeout()",
            Door::Join => ".join()",
            Door::Spawn => "spawn",
            Door::ThreadRun => "Thread::run",
            Door::Run => ".run()",
            Door::MachineCall => "a call that waits",
            Door::Synchronized => "synchronized",
        }
    }
}

/// Why the runtime refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Refusal {
    /// A wait for a future was handed an OS thread's handle.
    ThreadHandle,
    /// A join was handed a future's handle.
    FutureHandle,
    /// The handle names no row: never minted here, or consumed already.
    UnknownHandle,
    /// A task waited for its own handle, which would never settle.
    OwnHandle,
    /// A created thread was joined before anything started it.
    NeverStarted,
    /// A start named a thread that was started already, or none at all.
    NotStartable,
    /// The joined thread's body panicked.
    ThreadPanicked,
    /// The platform would not create a thread.
    ThreadRefused,
    /// The platform would not install the fault handler a task stack needs.
    StackFaultHandlerRefused,
    /// The platform would not reserve a task stack.
    StackRefused,
    /// The reserved stack cannot hold a task's first frame.
    StackTooSmall,
    /// This thread's task table is being destroyed, so nothing can be filed.
    TaskTableDestroyed,
    /// A coroutine frame too small for the state word every resume reads.
    FrameTooSmall,
    /// An unlock named a key no `synchronized` entry holds.
    UnknownLock,
    /// An unlock came from a task or thread that does not hold the lock.
    NotLockHolder,
}

impl Refusal {
    /// The reason, as the message states it after the door.
    pub(crate) const fn reason(self) -> &'static str {
        match self {
            Refusal::ThreadHandle => "the handle is an OS thread — call `.join()` on it",
            Refusal::FutureHandle => "the handle is a future — `await` it",
            Refusal::UnknownHandle => "unknown or already-consumed handle",
            Refusal::OwnHandle => "a task cannot wait for its own handle",
            Refusal::NeverStarted => "the thread was created and never run — call `run()` first",
            Refusal::NotStartable => {
                "the thread was started already, or the handle names no created thread"
            }
            Refusal::ThreadPanicked => "the thread's body panicked",
            Refusal::ThreadRefused => "the operating system refused to create a thread",
            Refusal::StackFaultHandlerRefused => {
                "this platform refused the stack-fault handler a task's stack needs"
            }
            Refusal::StackRefused => "the platform refused to reserve a stack",
            Refusal::StackTooSmall => "the reserved stack cannot hold a task's first frame",
            Refusal::TaskTableDestroyed => {
                "this thread's task table is being destroyed, so the task cannot be filed"
            }
            Refusal::FrameTooSmall => "the coroutine frame is smaller than its state word",
            Refusal::UnknownLock => "unknown lock key (double unlock?)",
            Refusal::NotLockHolder => {
                "unlock called by a task or thread that does not hold the lock"
            }
        }
    }
}

/// Room for one composed message. A design bound, not a measurement: it holds
/// the longest door beside the longest reason with margin, and a message past
/// it is truncated with a marker rather than grown onto the heap.
const REFUSAL_MESSAGE_BYTES: usize = 192;

/// One composed refusal message, on the stack.
pub(crate) type RefusalMessage = StackStr<REFUSAL_MESSAGE_BYTES>;

/// The message `door` raises for `refusal` — the one wording of every pair.
pub(crate) fn message(door: Door, refusal: Refusal) -> RefusalMessage {
    let mut text = RefusalMessage::new();
    // Infallible: `StackStr` truncates instead of failing, and the marker is
    // stamped over the tail because an append would itself be dropped.
    let _ = write!(text, "{}: {}", door.spelling(), refusal.reason());
    text.mark_truncated("…");
    text
}

/// Raise `IllegalStateException` carrying [`message`] on this thread's slot.
/// The caller answers its sentinel; codegen's post-call poll delivers the raise.
pub(crate) fn raise(door: Door, refusal: Refusal) {
    marshal::raise(
        exception_name::ILLEGAL_STATE,
        message(door, refusal).as_str(),
    );
}

/// How the runtime gives a launch's argument block back: when a door refuses
/// it, and when a coroutine that took the arguments without unpacking them is
/// over.
///
/// The block's size and what each argument is owed are known only to the code
/// that packed it, so the caller hands the door a function that unpacks the
/// block, frees it and releases what it handed over. A launch that packed
/// nothing passes none.
#[derive(Debug, Clone, Copy)]
pub(crate) struct LaunchReclaim {
    hand_back: Option<extern "C" fn(*mut u8)>,
}

impl LaunchReclaim {
    /// The reclaim of a launch that packed no argument.
    pub(crate) const NONE: Self = Self { hand_back: None };

    /// The reclaim a launch door was handed, null included.
    pub(crate) const fn new(hand_back: Option<extern "C" fn(*mut u8)>) -> Self {
        Self { hand_back }
    }

    /// Give `arg` back to its caller's function, which frees it.
    pub(crate) fn release(self, arg: *mut u8) {
        if let Some(hand_back) = self.hand_back {
            hand_back(arg);
        }
    }

    /// Refuse the launch that published `arg`: give the block back to its
    /// caller's function, then raise `reason` under `door`.
    ///
    /// The block goes back first, so the destructors it runs find an empty
    /// exception slot, and the raise is what the caller's poll then reads.
    /// The door must not have run or published the launch: after this call
    /// `arg` is freed.
    pub(crate) fn refuse(self, arg: *mut u8, door: Door, reason: Refusal) {
        self.release(arg);
        raise(door, reason);
    }
}

#[cfg(test)]
mod tests {
    use core::sync::atomic::{AtomicUsize, Ordering};

    use super::*;
    use crate::marshal::AxleException;

    /// The block a refused launch handed back, as the address it was given.
    static HANDED_BACK: AtomicUsize = AtomicUsize::new(0);

    /// An address no allocation has, standing for an argument block.
    const BLOCK_ADDRESS: usize = 0x5a5a_0000;

    extern "C" fn records_the_block(arg: *mut u8) {
        HANDED_BACK.store(arg as usize, Ordering::SeqCst);
    }

    /// A refused launch hands its block back and raises, in one step: a door
    /// that only raised would leave the block and its arguments with nobody.
    #[test]
    fn test_refuse_hands_the_block_back_and_raises() {
        HANDED_BACK.store(0, Ordering::SeqCst);
        AxleException::reset_last_raised();

        let reclaim = LaunchReclaim::new(Some(records_the_block));
        reclaim.refuse(BLOCK_ADDRESS as *mut u8, Door::Spawn, Refusal::StackRefused);

        assert_eq!(HANDED_BACK.load(Ordering::SeqCst), BLOCK_ADDRESS);
        let (class, text) = AxleException::last_raised().expect("refuse must raise");
        assert_eq!(class, exception_name::ILLEGAL_STATE);
        assert_eq!(text, "spawn: the platform refused to reserve a stack");
    }

    /// A launch that packed nothing passes no function and still raises.
    #[test]
    fn test_refuse_without_a_reclaim_only_raises() {
        AxleException::reset_last_raised();
        LaunchReclaim::NONE.refuse(
            core::ptr::null_mut(),
            Door::ThreadRun,
            Refusal::ThreadRefused,
        );
        assert!(AxleException::last_raised().is_some());
    }

    const DOORS: [Door; 9] = [
        Door::Await,
        Door::FutureAll,
        Door::Timeout,
        Door::Join,
        Door::Spawn,
        Door::ThreadRun,
        Door::Run,
        Door::MachineCall,
        Door::Synchronized,
    ];

    const REFUSALS: [Refusal; 15] = [
        Refusal::ThreadHandle,
        Refusal::FutureHandle,
        Refusal::UnknownHandle,
        Refusal::OwnHandle,
        Refusal::NeverStarted,
        Refusal::NotStartable,
        Refusal::ThreadPanicked,
        Refusal::ThreadRefused,
        Refusal::StackFaultHandlerRefused,
        Refusal::StackRefused,
        Refusal::StackTooSmall,
        Refusal::TaskTableDestroyed,
        Refusal::FrameTooSmall,
        Refusal::UnknownLock,
        Refusal::NotLockHolder,
    ];

    #[test]
    fn test_message_door_and_reason_compose_with_a_colon() {
        assert_eq!(
            message(Door::Await, Refusal::UnknownHandle).as_str(),
            "await: unknown or already-consumed handle"
        );
        assert_eq!(
            message(Door::Join, Refusal::FutureHandle).as_str(),
            ".join(): the handle is a future — `await` it"
        );
    }

    /// Every pair fits the bound whole: a clipped message would read as a
    /// different, shorter refusal.
    #[test]
    fn test_message_every_pair_fits_without_truncation() {
        for door in DOORS {
            for refusal in REFUSALS {
                let text = message(door, refusal);
                let expected = door.spelling().len() + 2 + refusal.reason().len();
                assert_eq!(
                    text.as_str().len(),
                    expected,
                    "{door:?} / {refusal:?} was truncated"
                );
            }
        }
    }

    /// Each reason is worded once: two variants sharing a sentence would be
    /// two refusals a reader cannot tell apart.
    #[test]
    fn test_reason_every_refusal_has_a_distinct_sentence() {
        for (i, a) in REFUSALS.iter().enumerate() {
            for b in &REFUSALS[i + 1..] {
                assert_ne!(a.reason(), b.reason(), "{a:?} and {b:?} share a reason");
            }
        }
    }

    #[test]
    fn test_raise_arms_illegal_state_with_the_composed_message() {
        AxleException::reset_last_raised();
        raise(Door::Spawn, Refusal::StackRefused);
        let (class, text) = AxleException::last_raised().expect("raise must record the throw");
        assert_eq!(class, exception_name::ILLEGAL_STATE);
        assert_eq!(text, "spawn: the platform refused to reserve a stack");
    }
}

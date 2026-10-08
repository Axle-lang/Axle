//! The register-save record every switch arm reads and writes, and the layout
//! the arms' assembly is written against.
//!
//! It lives beside the assembly rather than with the task that embeds it: the
//! four arms address its fields by literal offset, so the type and the
//! assertions pinning those offsets are one fact, and a field reordered here is
//! a build failure in this folder instead of a task returning to the wrong
//! instruction. [`crate::task::tcb`] places a context at the head of every task
//! block and re-exports the type for the carrier.

/// The registers a switch saves and restores, the extent of the stack it runs
/// on, and one word the caller exchanges across a switch.
///
/// `repr(C)` with `sp` first is the contract the arms' assembly is written
/// against: it addresses the saved stack pointer at offset zero.
#[repr(C)]
pub struct TaskContext {
    /// The stack pointer this context resumes on. Owned by the switch.
    pub sp: usize,
    /// A word the *caller* exchanges across a switch — the allocator state a
    /// task carries, for instance. The assembly never addresses it.
    pub ctx_extra: *mut core::ffi::c_void,
    /// The high address of the stack this context runs on, written from the live
    /// platform state by the switch that leaves it.
    pub stack_base: usize,
    /// The low address the stack may be pushed to before the platform must be
    /// asked for more, also written by the switch that leaves.
    pub stack_limit: usize,
    /// The lowest address of the reservation the stack lives in — the word
    /// Windows keeps as `TEB.DeallocationStack` and grows a guarded stack down
    /// to. Written by the switch that leaves, like the two above; the unix arms
    /// never touch it.
    pub stack_reservation: usize,
}

impl TaskContext {
    /// A context no task has been saved into: what a caller offers as the
    /// *from* of its first switch.
    ///
    /// The extent words are zero, and never read: the switch that leaves this
    /// context fills them from the running thread.
    pub const fn empty() -> TaskContext {
        TaskContext {
            sp: 0,
            ctx_extra: core::ptr::null_mut(),
            stack_base: 0,
            stack_limit: 0,
            stack_reservation: 0,
        }
    }
}

// The arms write the saved stack pointer at offset zero and address the three
// extent words at the literal byte offsets 16, 24 and 32 their assembly spells;
// a field reordered or a member added would be a miscompile no test sees until
// a task returns to the wrong instruction or a thread runs on the wrong stack.
const _: () = assert!(core::mem::offset_of!(TaskContext, sp) == 0);
const _: () = assert!(core::mem::offset_of!(TaskContext, ctx_extra) == 8);
const _: () = assert!(core::mem::offset_of!(TaskContext, stack_base) == 16);
const _: () = assert!(core::mem::offset_of!(TaskContext, stack_limit) == 24);
const _: () = assert!(core::mem::offset_of!(TaskContext, stack_reservation) == 32);
const _: () = assert!(core::mem::size_of::<TaskContext>() == 40);

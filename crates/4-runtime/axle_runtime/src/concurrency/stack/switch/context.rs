//! The register-save record every switch arm reads and writes, and the layout
//! the arms' assembly is written against.
//!
//! It lives beside the assembly rather than with the task that embeds it. The
//! Windows arms take their field offsets as `const` operands from
//! `offsets`; the unix arms touch only `sp`, at offset zero. The assertions
//! below pin that layout, so a field reordered here is a build failure in this
//! folder instead of a task returning to the wrong instruction.
//! [`crate::task::tcb`] places a context at the head of every task block and
//! re-exports the type for the carrier.

/// What `activation_stack` holds in a context no switch has saved into: it
/// carries no activation-context stack, so a switch *to* it leaves the thread's
/// pointer alone.
///
/// A distinct value rather than zero, because a thread's saved pointer is a
/// genuine word whose restoration must be exact: were zero the "carries none"
/// marker, a carrier that saved a zero word would resume without rewriting the
/// TEB and keep the pointer of the task it just left. Every save overwrites
/// this marker, so a context switched to *after* being switched from always
/// holds the exact word it left under.
pub(crate) const ACTIVATION_STACK_UNSET: usize = usize::MAX;

/// The registers a switch saves and restores, the extent of the stack it runs
/// on, the activation-context stack pointer, and one word the caller exchanges
/// across a switch.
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
    /// The activation-context stack this context runs under — the word Windows
    /// keeps as `TEB.ActivationContextStackPointer`. Written by the switch that
    /// leaves, like the extent words. [`ACTIVATION_STACK_UNSET`] in a context
    /// being switched *to* means it carries none, and the thread's word is left
    /// as it is; any other value, zero included, is written to the TEB as given.
    /// The unix arms never touch it.
    pub activation_stack: usize,
}

impl TaskContext {
    /// A context no task has been saved into: what a caller offers as the
    /// *from* of its first switch.
    ///
    /// The extent words are zero, and never read: the switch that leaves this
    /// context fills them from the running thread. The activation-stack word is
    /// [`ACTIVATION_STACK_UNSET`], which the same switch overwrites.
    pub const fn empty() -> TaskContext {
        TaskContext {
            sp: 0,
            ctx_extra: core::ptr::null_mut(),
            stack_base: 0,
            stack_limit: 0,
            stack_reservation: 0,
            activation_stack: ACTIVATION_STACK_UNSET,
        }
    }
}

// Every arm writes the saved stack pointer at offset zero, and the Windows arms
// reach the extent words and the activation-stack word through `offsets`. A field
// reordered or a member added would be a miscompile no test sees until a task
// returns to the wrong instruction or a thread runs on the wrong stack, so the
// layout is pinned here.
const _: () = assert!(core::mem::offset_of!(TaskContext, sp) == 0);
const _: () = assert!(core::mem::offset_of!(TaskContext, ctx_extra) == 8);
const _: () = assert!(core::mem::offset_of!(TaskContext, stack_base) == 16);
const _: () = assert!(core::mem::offset_of!(TaskContext, stack_limit) == 24);
const _: () = assert!(core::mem::offset_of!(TaskContext, stack_reservation) == 32);
const _: () = assert!(core::mem::offset_of!(TaskContext, activation_stack) == 40);
const _: () = assert!(core::mem::size_of::<TaskContext>() == 48);

/// Byte offsets of the fields the Windows arms address, derived from the
/// layout itself so the assembly takes them as operands rather than digits.
#[cfg(target_family = "windows")]
pub(crate) mod offsets {
    use super::TaskContext;

    /// `TaskContext::sp`.
    pub(crate) const SAVED_STACK_POINTER: usize = core::mem::offset_of!(TaskContext, sp);
    /// `TaskContext::stack_base`.
    pub(crate) const STACK_BASE: usize = core::mem::offset_of!(TaskContext, stack_base);
    /// `TaskContext::stack_limit`.
    pub(crate) const STACK_LIMIT: usize = core::mem::offset_of!(TaskContext, stack_limit);
    /// `TaskContext::stack_reservation`.
    pub(crate) const STACK_RESERVATION: usize =
        core::mem::offset_of!(TaskContext, stack_reservation);
    /// `TaskContext::activation_stack`.
    pub(crate) const ACTIVATION_STACK: usize = core::mem::offset_of!(TaskContext, activation_stack);
}

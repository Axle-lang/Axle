//! The context-switch ABI: the two primitives a stackful task is built on,
//! hand-written per platform ABI.
//!
//! **Entry**: a [`TaskContext`] whose `sp` names either a frame this pair saved
//! earlier or — for `axle_task_enter` alone — the top of a stack nothing has
//! used yet, 16-byte aligned. **Exit**: the callee-saved set and the stack
//! pointer of the arm below are exactly what they were when that context last
//! left, and nothing else is promised. The record and the offsets the assembly
//! addresses it by are [`context`]'s, asserted there beside the fields.
//!
//! **Two primitives, not one mode of one.** `axle_task_enter` is a one-way
//! jump: it loads `to`'s stack and never returns to its caller, so it needs no
//! saved frame and no context to save into, and it is compiled for the arms'
//! tests alone — a production build reaches a fresh context through
//! [`init_resume_context`] and the switch. [`axle_task_switch`] is the
//! symmetric pair — each side saves itself into its own `TaskContext` and
//! resumes where it left off. A context reached by `switch` is therefore one a
//! `switch` or an `enter` made live; a context no one has entered or switched
//! to has no frame for `switch` to restore.
//!
//! **`ctx_extra` belongs to the caller.** Both routines address a context's
//! `sp` (offset 0), its three stack extent words and its activation-context
//! stack word where the arm's ABI keeps them there, and the register set —
//! nothing else, and `ctx_extra` least of all. What
//! rides the switch point — the allocator state a task carries, for instance —
//! is swapped by the caller beside the call: this pair is deliberately blind to
//! it, which is what keeps an arena out of an ABI that would otherwise have to
//! know what an arena is.
//!
//! **Why hand-written.** There is no portable intrinsic for "save the
//! callee-saved set and swap stacks": `llvm.eh.sjlj` and the coroutine
//! intrinsics are a different shape, they are unavailable to a `#[no_std]`
//! static library, and neither of them is a symmetric two-way switch. Each arm
//! is therefore `naked_asm!` naming the registers its ABI makes
//! callee-saved-and-therefore-the-switch's-business.
//!
//! **The frame count is the arm's own.** What each arm exports is its ABI's
//! frame size, and nothing in the language connects a number to a sequence of
//! pushes: an arm whose assembly and whose count drift apart writes the resume
//! trampoline's return address at a word the restore half's `ret` never reads,
//! and the first switch of a fresh task jumps to nothing. The count is
//! therefore the arm's to keep in step with the assembly under it, and the
//! tests are where a drift shows — they switch for real.
//!
//! **The stack bounds ride the context.** A context switched to on Windows must
//! leave the TEB describing the stack it is now running on — `StackBase`,
//! `StackLimit` and `DeallocationStack` — or the OS has no guard page to grow
//! and no stack-overflow detection behind the first deep call. Those bounds are
//! not a value a caller holds: they exist only in the live TEB, which is what
//! the thread being left must read back when it resumes — so all three travel
//! as `TaskContext.stack_base` / `.stack_limit` / `.stack_reservation` instead
//! of as an argument. The switch stores the live bounds on `from` before it
//! loads `to`'s; `ctx_extra` stays opaque and unread, above. The unix arms
//! never touch the three fields: on POSIX the mapping itself is what bounds a
//! stack, and the kernel keeps no per-thread copy to keep current.
//!
//! **So does the activation-context stack.** The Windows arms also exchange
//! `TEB.ActivationContextStackPointer` through `TaskContext.activation_stack`,
//! each task owning a stack of its own, so that a task suspended between an
//! activation and its deactivation cannot have its frame popped by another
//! task of the same thread. A context switched to that no switch has
//! saved into holds `ACTIVATION_STACK_UNSET` and leaves the thread's pointer as
//! it is; a saved word, zero included, is written back exactly. A block that
//! drops hands the frames the loader pushed on that stack to the loader's own
//! deallocation routine, which is what releases a task cancelled between an
//! activation and its deactivation.
//!
//! **The resume frame is the save half's shape, mirrored.** A task that has
//! never run has no saved frame, so one is laid for it: [`init_resume_context`]
//! writes the words the restore half pops, puts `resume_trampoline` in the slot
//! the restore returns through, and parks the task's entry and argument
//! immediately above. The switch never learns the task is fresh — it performs
//! the same restore it performs on a task suspended a thousand times.
//! [`CONTEXT_WORDS`] is how many words that block is on this arm, which is what
//! lets a stack lay one without knowing the register set.
//!
//! **Not every callee-saved register is the switch's business.** The integer
//! and vector sets below are, because a context swap is a call that returns
//! somewhere else. `rax` and the argument registers are not: the caller spills
//! those around any call, and it is the caller of *this* pair that decides what
//! to do about them.
//!
//! # The arms
//!
//! | Arm | Target | Saved |
//! |---|---|---|
//! | `x86_64_unix` | `x86_64`, unix | `rbx`, `rbp`, `r12`-`r15`, `rsp`, `mxcsr`, x87 control word |
//! | `x86_64_win64` | `x86_64`, windows | the unix set **plus** `rsi`, `rdi`, `xmm6`-`xmm15`, the TEB's `StackBase` / `StackLimit` / `DeallocationStack` rewritten from the context's three bound words, and `ActivationContextStackPointer` from its fourth |
//! | `aarch64_aapcs64` | `aarch64`, unix | `x19`-`x29`, `x30`, `sp`, `d8`-`d15`, `fpcr`, `fpsr` |
//! | `aarch64_win64` | `aarch64`, windows | the AAPCS64 set **plus** the TEB stack bounds and activation-context stack pointer |
//!
//! A target matching none of the four is a `compile_error!` rather than a
//! silently wrong arm.
//!
//! # A shadow stack refuses the switch
//!
//! Every arm resumes a context with a `ret` into a return address the *other*
//! stack's `call` pushed. A hardware shadow stack — Intel CET's user-mode
//! shadow stack, which Windows enables for an image linked `/CETCOMPAT` and
//! Linux for a binary whose every object carries the `SHSTK` property — keeps
//! one per thread and checks each `ret` against the `call` it pairs with, so the
//! first switch of a process running under one is a control-protection fault.
//! None of the arms switches the shadow stack along with `sp`. The invariant
//! is therefore on the image: a program linking this runtime must not opt into
//! a user shadow stack, and nothing in the runtime asks the platform whether
//! one is active.

mod context;

pub use context::TaskContext;
#[cfg(target_family = "windows")]
pub(crate) use context::{offsets as context_offsets, ACTIVATION_STACK_UNSET};

#[cfg(target_family = "windows")]
mod activation_release;
#[cfg(target_family = "windows")]
mod activation_stack;
#[cfg(target_family = "windows")]
mod teb;

#[cfg(target_family = "windows")]
pub(crate) use activation_stack::ActivationContextStack;
#[cfg(target_family = "windows")]
pub(crate) use teb::{
    TEB_ACTIVATION_CONTEXT_STACK_OFFSET, TEB_DEALLOCATION_STACK_OFFSET, TEB_STACK_BASE_OFFSET,
    TEB_STACK_LIMIT_OFFSET,
};

// `axle_task_enter` is re-exported under `test` alone: a production build
// reaches a fresh context through `init_resume_context` + `axle_task_switch`,
// and the one-way half exists to be driven by the arm's own tests.

#[cfg(all(target_arch = "x86_64", target_family = "unix"))]
#[path = "x86_64_unix.rs"]
mod x86_64_unix;
#[cfg(all(target_arch = "x86_64", target_family = "unix", test))]
pub(crate) use x86_64_unix::axle_task_enter;
#[cfg(all(target_arch = "x86_64", target_family = "unix"))]
pub(crate) use x86_64_unix::{axle_task_switch, init_resume_context, CONTEXT_WORDS};

#[cfg(all(target_arch = "x86_64", target_family = "windows"))]
#[path = "x86_64_win64.rs"]
mod x86_64_win64;
#[cfg(all(target_arch = "x86_64", target_family = "windows", test))]
pub(crate) use x86_64_win64::axle_task_enter;
#[cfg(all(target_arch = "x86_64", target_family = "windows"))]
pub(crate) use x86_64_win64::{axle_task_switch, init_resume_context, CONTEXT_WORDS};

#[cfg(all(target_arch = "aarch64", target_family = "unix"))]
#[path = "aarch64_aapcs64.rs"]
mod aarch64_aapcs64;
#[cfg(all(target_arch = "aarch64", target_family = "unix", test))]
pub(crate) use aarch64_aapcs64::axle_task_enter;
#[cfg(all(target_arch = "aarch64", target_family = "unix"))]
pub(crate) use aarch64_aapcs64::{axle_task_switch, init_resume_context, CONTEXT_WORDS};

#[cfg(all(target_arch = "aarch64", target_family = "windows"))]
#[path = "aarch64_win64.rs"]
mod aarch64_win64;
#[cfg(all(target_arch = "aarch64", target_family = "windows", test))]
pub(crate) use aarch64_win64::axle_task_enter;
#[cfg(all(target_arch = "aarch64", target_family = "windows"))]
pub(crate) use aarch64_win64::{axle_task_switch, init_resume_context, CONTEXT_WORDS};

// Reaching this is a target the compiler links for but nothing here can switch
// on. Both halves of the pair must exist together: a stack a task runs on
// without a switch that knows the platform's callee-saved set is a corruption,
// not a missing optimisation.
#[cfg(not(any(
    all(target_arch = "x86_64", target_family = "unix"),
    all(target_arch = "x86_64", target_family = "windows"),
    all(target_arch = "aarch64", target_family = "unix"),
    all(target_arch = "aarch64", target_family = "windows"),
)))]
compile_error!(
    "axle_runtime: the context-switch ABI has no arm for this target — add a \
     `switch/<arch>_<abi>.rs` beside the four that exist, and name it in the arm \
     dispatch above"
);

/// The alignment every ABI this runtime supports requires of the stack pointer
/// where a resume frame is anchored and where its entry is called.
///
/// One value for the four arms, because a stack lays a frame without knowing
/// which arm will consume it: the anchor
/// [`Stack::prepare_resume`](crate::stack::block::Stack::prepare_resume) rounds
/// down to and the mask the arms clear `sp` with are the same number, or the
/// frame the switch restores is not the frame that was written.
pub(crate) const RESUME_ALIGNMENT: usize = 16;

/// [`RESUME_ALIGNMENT`] as the mask an `and` takes. The x86-64
/// `axle_task_enter` clears the low bits of a caller-supplied stack pointer with
/// it, which is what lands `sp` on the boundary below whatever the caller
/// offered; the AArch64 arms spell the mask as the logical immediate their
/// `and` encodes.
#[cfg(all(test, target_arch = "x86_64"))]
pub(crate) const NEG_RESUME_ALIGNMENT: usize = RESUME_ALIGNMENT.wrapping_neg();

#[cfg(test)]
mod tests;

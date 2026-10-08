//! AArch64 AAPCS64 — the arm behind every unix aarch64 target.
//!
//! The callee-saved set here is the general-purpose `x19`-`x29` plus the link
//! register `x30`. `x30` has to be saved with them rather than treated as the
//! return address of the `bl` that got us here: falling into a `switch` through
//! a tail call can leave `x30` holding the caller's own return address, and a
//! `ret` would then return past the context that is supposed to resume.
//!
//! The vector half is `d8`-`d15` — the low 64 bits of `v8`-`v15`, which is the
//! whole of those registers AAPCS64 makes callee-saved. `fpcr` and `fpsr` are
//! saved beside them for the same reason the x86-64 arm saves `mxcsr`: control
//! state two contexts can disagree about, silently, is state the switch owns.
//!
//! The stack pointer is written into the context and loaded back out, never
//! pushed: AArch64 has no push instruction, and the frame is one `sub sp`
//! whose exact size the restore half must walk back.

use super::{TaskContext, RESUME_ALIGNMENT};

/// Words in the block [`axle_task_switch`] writes into a context and loads back
/// out of one: eleven pairs — six of `x19`-`x30`, the `fpcr`/`fpsr` pair and
/// four of `d8`-`d15`.
pub(crate) const CONTEXT_WORDS: usize = 22;

/// The frame word the restore half's `ret` jumps through — the `x30` slot.
const RETURN_WORD: usize = 11;

/// Lay the resume frame of a task that has never run, so that a context whose
/// `sp` is `base` resumes by calling `entry(arg)`.
///
/// Every word is written: the FP control registers get the architectural
/// defaults — round-to-nearest, no flush-to-zero — and the general registers
/// zero, because a fresh task has no previous values and reading uninitialised
/// stack would make the first scheduled task's behaviour depend on what ran
/// before it.
///
/// # Safety
///
/// `base` must be 16-byte aligned, must be the lowest address of a writable
/// region of `CONTEXT_WORDS` words plus two, and `entry` must not return. The
/// frame is written for [`axle_task_switch`] alone to consume.
pub(crate) unsafe fn init_resume_context(
    base: *mut usize,
    entry: extern "C" fn(*mut u8),
    arg: *mut u8,
) {
    assert_eq!(
        base as usize % RESUME_ALIGNMENT,
        0,
        "a resume frame's base must be 16-byte aligned, and CONTEXT_WORDS is even \
         by construction, so the restore leaves `sp` where the trampoline's `blr` \
         requires it"
    );
    // SAFETY: the caller owns `[base, base + CONTEXT_WORDS * 8 + 16)` and every
    // write is inside it; the last two words are the entry and the argument the
    // trampoline reads, at the offsets its own `sp` will have. The `x30` slot
    // is where the restore's `ret` jumps, which is why the trampoline goes
    // there and not at the end of the block: the two `stp` pairs holding the FP
    // control registers and `d8`-`d15` sit at higher addresses than it, and the
    // restore walks past them before returning.
    unsafe {
        for i in 0..RETURN_WORD {
            core::ptr::write(base.add(i), 0);
        }
        core::ptr::write(
            base.add(RETURN_WORD),
            resume_trampoline as *const () as usize,
        );
        for i in RETURN_WORD + 1..CONTEXT_WORDS {
            core::ptr::write(base.add(i), 0);
        }
        core::ptr::write(base.add(CONTEXT_WORDS), entry as usize);
        core::ptr::write(base.add(CONTEXT_WORDS + 1), arg as usize);
    }
}

/// Where a resume frame's `ret` lands — the entry point a task that has never
/// run begins at.
///
/// It exists because the two halves of a resume disagree about who supplies the
/// arguments: the restore half loads registers, so the entry cannot be reached
/// with `x0` set. The frame parks the entry and its argument above the context
/// instead, the restore leaves `sp` pointing at them, and this reads them into
/// the registers a C entry expects.
///
/// # Safety
///
/// Reached only as the return slot of a frame [`init_resume_context`] wrote,
/// with `sp` at the entry word and 16-byte aligned. `brk #1` is a defined trap:
/// an entry that returns has nothing to return to.
#[unsafe(naked)]
pub(crate) unsafe extern "C" fn resume_trampoline() {
    // SAFETY: `[sp]` and `[sp + 8]` are the entry and the argument
    // `init_resume_context` wrote, and the resume left `sp` at their base,
    // 16-byte aligned — the alignment AAPCS64 requires of `sp` at every
    // instruction, including the `blr`. `x9` is scratch.
    core::arch::naked_asm!("ldr x9, [sp]", "ldr x0, [sp, #8]", "blr x9", "brk #1",);
}

/// Save the calling context into `from`, load `to`, and resume it.
///
/// Parameters arrive in `x0` (`from`) and `x1` (`to`). The three stack-bound
/// words are unread on unix.
///
/// # Safety
///
/// `from` must be a live `TaskContext` this thread may write, and `to` one
/// whose `sp` is a frame this same routine saved or a resume frame
/// [`init_resume_context`] laid. On return the caller is running on `to`'s
/// stack.
#[unsafe(naked)]
pub(crate) unsafe extern "C" fn axle_task_switch(_from: *mut TaskContext, _to: *const TaskContext) {
    // SAFETY: the ABI facts relied on are the ones the module header names —
    // arguments in `x0`-`x1`, the callee-saved set above, `sp` 16-byte aligned
    // at entry and therefore still aligned after the 176-byte frame. That frame
    // is exactly what the restore half reads: eleven pairs, the FP control pair
    // among them, no padding word, so `add sp, sp, #176` walks back to the
    // entry `sp`. `x3`/`x4` are scratch, and both are dead before the pop
    // pairs that would otherwise have to preserve them.
    core::arch::naked_asm!(
        // ── save ───────────────────────────────────────────────────────────
        "sub sp, sp, #176",
        "stp x19, x20, [sp, #0]",
        "stp x21, x22, [sp, #16]",
        "stp x23, x24, [sp, #32]",
        "stp x25, x26, [sp, #48]",
        "stp x27, x28, [sp, #64]",
        "stp x29, x30, [sp, #80]",
        "mrs x3, fpcr",
        "mrs x4, fpsr",
        "stp x3, x4, [sp, #96]",
        "stp d8, d9, [sp, #112]",
        "stp d10, d11, [sp, #128]",
        "stp d12, d13, [sp, #144]",
        "stp d14, d15, [sp, #160]",
        // `from.sp` — offset 0, asserted in `context`.
        "mov x3, sp",
        "str x3, [x0]",
        // ── restore ────────────────────────────────────────────────────────
        "ldr x3, [x1]",
        "mov sp, x3",
        "ldp x19, x20, [sp, #0]",
        "ldp x21, x22, [sp, #16]",
        "ldp x23, x24, [sp, #32]",
        "ldp x25, x26, [sp, #48]",
        "ldp x27, x28, [sp, #64]",
        "ldp x29, x30, [sp, #80]",
        "ldp x3, x4, [sp, #96]",
        "msr fpcr, x3",
        "msr fpsr, x4",
        "ldp d8, d9, [sp, #112]",
        "ldp d10, d11, [sp, #128]",
        "ldp d12, d13, [sp, #144]",
        "ldp d14, d15, [sp, #160]",
        "add sp, sp, #176",
        "ret",
    );
}

/// Load `to`'s stack and call `entry(arg)` on it, never returning to here.
///
/// Parameters arrive in `x0` (`to`), `x1` (`entry`) and `x2` (`arg`).
///
/// # Safety
///
/// `to.sp` must be the 16-byte-aligned top of a stack this thread owns and
/// nothing else is running on, with room for `entry`'s frame; `entry` must not
/// return. Violating the first runs the task off the end of its stack.
#[cfg(test)]
#[unsafe(naked)]
pub(crate) unsafe extern "C" fn axle_task_enter(
    _to: *const TaskContext,
    _entry: extern "C" fn(*mut u8),
    _arg: *mut u8,
) -> ! {
    // SAFETY: AArch64 cannot load into `sp` directly, hence the scratch `x9`.
    // The mask drops at most 15 unused bytes below the caller's `to.sp` and buys
    // the alignment AAPCS64 requires at the `blr`; `axle_task_switch` restores
    // `sp` verbatim instead, into a frame aligned when it was pushed. `x0` is
    // overwritten only after the context pointer is consumed, and `brk #1`
    // traps an `entry` that returns.
    core::arch::naked_asm!(
        "ldr x9, [x0]",
        "and x9, x9, #0xfffffffffffffff0",
        "mov sp, x9",
        "mov x0, x2",
        "blr x1",
        "brk #1",
    );
}

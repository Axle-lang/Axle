//! x86-64 System V — the arm behind every unix x86-64 target.
//!
//! The callee-saved set of this ABI is `rbx`, `rbp`, `r12`-`r15`, and it has no
//! vector registers in it at all: `xmm0`-`xmm15` are caller-saved, so a switch
//! that spilled them would be saving state the caller already has somewhere
//! else. What is *not* caller-saved is the part of the floating-point control
//! state the ABI also calls callee-saved — `mxcsr`'s control bits and the x87
//! control word — and those two are saved beside the registers, because two
//! contexts that disagree about the rounding direction disagree silently.
//!
//! `rsp` is saved by being written into the context rather than pushed, and
//! restored by loading it; the return address that resumes the context is the
//! word the matching `ret` pops off the restored frame, which is what makes the
//! two halves symmetric.

#[cfg(test)]
use super::NEG_RESUME_ALIGNMENT;
use super::{TaskContext, RESUME_ALIGNMENT};

/// Words in the block [`axle_task_switch`] writes into a context and pops back
/// out of one: 8 bytes of control words, the six callee-saved registers, and
/// the return address it returns through.
pub(crate) const CONTEXT_WORDS: usize = 8;

/// Lay the resume frame of a task that has never run, so that a context whose
/// `sp` is `base` resumes by calling `entry(arg)`.
///
/// Every word is written: the control words get the architectural defaults —
/// exceptions masked, round-to-nearest — and the registers zero, because a
/// fresh task has no previous values and reading uninitialised stack would make
/// the first scheduled task's behaviour depend on what ran before it.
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
    /// `mxcsr`'s reset state: every exception masked, round-to-nearest.
    const MXCSR_DEFAULT: usize = 0x1f80;
    /// The x87 control word's reset state: extended precision, all masked.
    const FCW_DEFAULT: usize = 0x037f;

    assert_eq!(
        base as usize % RESUME_ALIGNMENT,
        0,
        "a resume frame's base must be 16-byte aligned, and CONTEXT_WORDS is even \
         by construction, so the restore leaves `sp` where the trampoline's `call` \
         requires it"
    );
    // SAFETY: the caller owns `[base, base + CONTEXT_WORDS * 8 + 16)` and every
    // write is inside it; the last two words are the entry and the argument the
    // trampoline reads, at the offsets its own `rsp` will have. The two control
    // values share one word because `ldmxcsr` reads a `u32` at the frame's first
    // byte and `fldcw` a `u16` at byte 4 — little-endian, as every target this
    // arm serves is.
    unsafe {
        core::ptr::write(base, MXCSR_DEFAULT | (FCW_DEFAULT << 32));
        for i in 1..CONTEXT_WORDS - 1 {
            core::ptr::write(base.add(i), 0);
        }
        // The word `ret` pops.
        core::ptr::write(
            base.add(CONTEXT_WORDS - 1),
            resume_trampoline as *const () as usize,
        );
        core::ptr::write(base.add(CONTEXT_WORDS), entry as usize);
        core::ptr::write(base.add(CONTEXT_WORDS + 1), arg as usize);
    }
}

/// Where a resume frame's `ret` lands — the entry point a task that has never
/// run begins at.
///
/// It exists because the two halves of a resume disagree about who supplies the
/// arguments: the restore half pops registers, so the entry cannot be reached
/// with `rdi` set. The frame parks the entry and its argument above the context
/// instead, the restore's `ret` leaves `rsp` pointing at them, and this reads
/// them into the registers a C entry expects.
///
/// # Safety
///
/// Reached only as the return slot of a frame [`init_resume_context`] wrote,
/// with `rsp` at the entry word and 16-byte aligned. `ud2` is a defined trap:
/// an entry that returns has nothing to return to.
#[unsafe(naked)]
pub(crate) unsafe extern "C" fn resume_trampoline() {
    // SAFETY: `[rsp]` and `[rsp + 8]` are the entry and the argument
    // `init_resume_context` wrote; the resume left `rsp` at their base,
    // 16-byte aligned, which is the alignment this ABI requires immediately
    // before a `call`. The callee's own return address goes below them, into
    // memory the trampoline has already finished with.
    core::arch::naked_asm!(
        "mov rdi, qword ptr [rsp + 8]",
        "call qword ptr [rsp]",
        "ud2",
    );
}

/// Save the calling context into `from`, load `to`, and resume it.
///
/// A naked function cannot name its arguments, so the body reads the ABI
/// registers. The three stack-bound words are unread on unix.
///
/// # Safety
///
/// `from` must be a live `TaskContext` this thread may write, and `to` one
/// whose `sp` is a frame this same routine saved or a resume frame
/// [`init_resume_context`] laid. On return the caller is running on `to`'s
/// stack.
#[unsafe(naked)]
pub(crate) unsafe extern "C" fn axle_task_switch(_from: *mut TaskContext, _to: *const TaskContext) {
    // SAFETY: the ABI facts this body relies on are the ones the module header
    // names — `from` in `rdi`, `to` in `rsi` — and the frame it writes is the
    // frame its own restore path reads: 8 bytes of control words, then the six
    // callee-saved registers, then the return address. `mov [rdi], rsp` is the
    // save half; everything from `mov rsp, [rsi]` on is the restore half.
    core::arch::naked_asm!(
        // ── save ───────────────────────────────────────────────────────────
        "push rbp",
        "push rbx",
        "push r12",
        "push r13",
        "push r14",
        "push r15",
        "sub rsp, 8",
        "stmxcsr dword ptr [rsp]",
        "fnstcw word ptr [rsp + 4]",
        // `from.sp` — offset 0, asserted in `context`.
        "mov qword ptr [rdi], rsp",
        // ── restore ────────────────────────────────────────────────────────
        "mov rsp, qword ptr [rsi]",
        "ldmxcsr dword ptr [rsp]",
        "fldcw word ptr [rsp + 4]",
        "add rsp, 8",
        "pop r15",
        "pop r14",
        "pop r13",
        "pop r12",
        "pop rbx",
        "pop rbp",
        // Returns into the resuming context: its own return address is the word
        // its save half parked under these six registers.
        "ret",
    );
}

/// Load `to`'s stack and call `entry(arg)` on it, never returning to here.
///
/// Parameters arrive in `rdi` (`to`), `rsi` (`entry`) and `rdx` (`arg`); the
/// caller's frame is abandoned by design.
///
/// # Safety
///
/// `to.sp` must be the 16-byte-aligned top of a stack this thread owns and
/// nothing else is running on, with room for `entry`'s frame; `entry` must not
/// return.
#[cfg(test)]
#[unsafe(naked)]
pub(crate) unsafe extern "C" fn axle_task_enter(
    _to: *const TaskContext,
    _entry: extern "C" fn(*mut u8),
    _arg: *mut u8,
) -> ! {
    // SAFETY: the mask drops at most 15 unused bytes below the caller's `to.sp`
    // and buys the alignment this ABI requires before a `call`;
    // `axle_task_switch` restores `sp` verbatim instead, into a frame aligned
    // when it was pushed. `rdi` is loaded from `rdx` only after the old `rdi`
    // is consumed, and `ud2` traps an `entry` that returns.
    core::arch::naked_asm!(
        "mov rsp, qword ptr [rdi]",
        "and rsp, {neg}",
        "mov rdi, rdx",
        "call rsi",
        "ud2",
        neg = const NEG_RESUME_ALIGNMENT,
    );
}

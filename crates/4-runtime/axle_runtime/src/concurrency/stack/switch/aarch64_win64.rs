//! AArch64 Windows — the arm behind `aarch64-pc-windows-msvc`.
//!
//! The register set is AAPCS64's, unchanged: Windows on AArch64 keeps `x19`-`x29`
//! and `d8`-`d15` callee-saved exactly as the base ABI does. What is *not* the
//! base ABI's is the platform register. AAPCS64 makes `x18` a scratch register
//! the platform may claim; Windows claims it for the thread environment block,
//! which is where the stack bounds below are written.
//!
//! `NtTib` is the first member of the TEB, so `[x18, #0x08]` and
//! `[x18, #0x10]` are `NT_TIB.StackBase` and `NT_TIB.StackLimit`. They have to
//! be current for the stack the context is about to run on, for the same reason
//! the x86-64 Windows arm spells out: the kernel reads them to decide whether a
//! fault is a stack it may grow or a stack overflowing, and a task running on a
//! stack the TEB does not describe gets an access violation on its first deep
//! call instead of a grown stack.
//!
//! `TEB.DeallocationStack` (`[x18, #0x1478]`) travels with them, for the reason
//! the x86-64 Windows arm gives: the memory manager grows a guarded stack only
//! between that word and `StackBase`.
//!
//! The three words travel *on* the context, at `stack_base` / `stack_limit` /
//! `stack_reservation`, whose offsets the assembly takes from `context_offsets` — since
//! the outgoing bounds exist only in the live TEB. The switch saves the live
//! TEB into `from` **first** and only then writes `to`'s: in the other order
//! the task resumes believing it is on the stack it just left, and fails on its
//! first deep call, arbitrarily far from the switch.
//!
//! `TEB.ActivationContextStackPointer` travels as a fourth word, at
//! `activation_stack`, for the reason the x86-64 Windows
//! arm gives; a context no switch has saved into holds `ACTIVATION_STACK_UNSET` and
//! leaves the thread's pointer alone, while any saved word is written back
//! exactly. Fiber-local storage, which a fiber switch also trades, stays the
//! thread's.

use super::{
    context_offsets, TaskContext, ACTIVATION_STACK_UNSET, RESUME_ALIGNMENT,
    TEB_ACTIVATION_CONTEXT_STACK_OFFSET, TEB_DEALLOCATION_STACK_OFFSET, TEB_STACK_BASE_OFFSET,
    TEB_STACK_LIMIT_OFFSET,
};

/// Words in the block [`axle_task_switch`] writes into a context and loads back
/// out of one: the AAPCS64 arm's eleven pairs — six of `x19`-`x30`, the
/// `fpcr`/`fpsr` pair and four of `d8`-`d15`. `x18` and the TEB bounds are not
/// in the frame.
pub(crate) const CONTEXT_WORDS: usize = 22;

/// The frame word the restore half's `ret` jumps through — the `x30` slot.
const RETURN_WORD: usize = 11;

/// Lay the resume frame of a task that has never run, so that a context whose
/// `sp` is `base` resumes by calling `entry(arg)`.
///
/// Every word is written, for the reason the AAPCS64 arm spells out: a fresh
/// task has no previous values, and reading uninitialised stack would make the
/// first scheduled task's behaviour depend on what ran before it.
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
    // trampoline reads, at the offsets its own `sp` will have. `x18` is not part
    // of the frame: it is the platform register, holding the TEB the switch
    // rewrites from the target context's bound words, never a value a context
    // carries.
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
/// # Safety
///
/// Reached only as the return slot of a frame [`init_resume_context`] wrote,
/// with `sp` at the entry word and 16-byte aligned. `brk #1` is a defined trap:
/// an entry that returns has nothing to return to.
#[unsafe(naked)]
pub(crate) unsafe extern "C" fn resume_trampoline() {
    // SAFETY: `[sp]` and `[sp + 8]` are the entry and the argument
    // `init_resume_context` wrote, and the resume left `sp` at their base,
    // 16-byte aligned. The 32 bytes below `sp` are held for the callee's
    // parameter spills, which Windows does not require on this architecture:
    // reserving them costs a fresh stack 32 bytes, while not reserving them and
    // being wrong costs the callee its own frame.
    core::arch::naked_asm!(
        "ldr x9, [sp]",
        "ldr x0, [sp, #8]",
        "sub sp, sp, #32",
        "blr x9",
        "brk #1",
    );
}

/// Save the calling context into `from`, load `to`, and resume it.
///
/// Parameters arrive in `x0` (`from`) and `x1` (`to`); a naked function cannot
/// name its arguments, so the body reads the registers the ABI put them in.
///
/// On return the caller runs on `to`'s stack, this thread's TEB describes it,
/// and `from`'s four bound words (the three stack-extent words and the
/// activation-context stack pointer) hold the ones the outgoing stack had, so
/// that resuming `from` restores them.
///
/// # Safety
///
/// `from` must be a live `TaskContext` this thread may write, and `to` one
/// whose `sp` is a frame this same routine saved or a resume frame
/// [`init_resume_context`] laid, with its three extent words describing the
/// stack that `sp` is on and its `activation_stack` either
/// `ACTIVATION_STACK_UNSET` or the address of a live
/// `ACTIVATION_CONTEXT_STACK` that outlives every switch that exposes it.
#[unsafe(naked)]
pub(crate) unsafe extern "C" fn axle_task_switch(_from: *mut TaskContext, _to: *const TaskContext) {
    // SAFETY: the ABI facts relied on are the ones the module header names —
    // arguments in `x0` / `x1`, the AAPCS64 callee-saved set, `x18` holding the
    // TEB with its words at the `TEB_*_OFFSET` constants, the stack bounds at
    // `TaskContext` fields at the `context_offsets` operands. The 176-byte frame is
    // what the restore half reads, `add sp, sp, #176` walks back to the entry
    // `sp`, and `x3`/`x4` are scratch the frame's own `ldp x3, x4, [sp, #96]`
    // overwrites later. `x0` still holds `from` throughout, since only `sp` is
    // reloaded.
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
        "mov x3, sp",
        "str x3, [x0, #{ctx_sp}]",
        // ── restore on the target's stack ──────────────────────────────────
        // The outgoing bounds first, while this task is still on its own stack:
        // the writes that follow are what would otherwise destroy them.
        "ldr x3, [x18, #{teb_stack_base}]",
        "str x3, [x0, #{ctx_stack_base}]",
        "ldr x4, [x18, #{teb_stack_limit}]",
        "str x4, [x0, #{ctx_stack_limit}]",
        "ldr x3, [x18, #{teb_deallocation_stack}]",
        "str x3, [x0, #{ctx_stack_reservation}]",
        "ldr x4, [x18, #{teb_activation_stack}]",
        "str x4, [x0, #{ctx_activation_stack}]",
        // Then the stack, with the TEB rewrite right behind it: from here to the
        // TEB writes below, `sp` is on a stack the TEB does not describe yet,
        // and that window is as short as the ordering allows.
        "ldr x3, [x1, #{ctx_sp}]",
        "mov sp, x3",
        "ldr x3, [x1, #{ctx_stack_base}]",
        "str x3, [x18, #{teb_stack_base}]",
        "ldr x4, [x1, #{ctx_stack_limit}]",
        "str x4, [x18, #{teb_stack_limit}]",
        "ldr x3, [x1, #{ctx_stack_reservation}]",
        "str x3, [x18, #{teb_deallocation_stack}]",
        // A context no switch has saved into carries no activation stack and
        // leaves the thread's own pointer in place; any saved word, a zero one
        // included, is written back exactly. `cmn` adds the negation of the
        // marker, so it sets Z exactly when the word is the marker.
        "ldr x4, [x1, #{ctx_activation_stack}]",
        "cmn x4, #{activation_stack_unset_negated}",
        "b.eq 2f",
        "str x4, [x18, #{teb_activation_stack}]",
        "2:",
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
        ctx_sp = const context_offsets::SAVED_STACK_POINTER,
        ctx_stack_base = const context_offsets::STACK_BASE,
        ctx_stack_limit = const context_offsets::STACK_LIMIT,
        ctx_stack_reservation = const context_offsets::STACK_RESERVATION,
        ctx_activation_stack = const context_offsets::ACTIVATION_STACK,
        teb_stack_base = const TEB_STACK_BASE_OFFSET,
        teb_stack_limit = const TEB_STACK_LIMIT_OFFSET,
        teb_deallocation_stack = const TEB_DEALLOCATION_STACK_OFFSET,
        teb_activation_stack = const TEB_ACTIVATION_CONTEXT_STACK_OFFSET,
        activation_stack_unset_negated = const ACTIVATION_STACK_UNSET.wrapping_neg(),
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
/// return; `to`'s three extent words must describe that stack, since they
/// become the TEB's before `entry` runs, and its `activation_stack` must be
/// `ACTIVATION_STACK_UNSET` or the address of a live `ACTIVATION_CONTEXT_STACK`.
/// Nothing saves the live TEB: this routine never comes back.
#[cfg(test)]
#[unsafe(naked)]
pub(crate) unsafe extern "C" fn axle_task_enter(
    _to: *const TaskContext,
    _entry: extern "C" fn(*mut u8),
    _arg: *mut u8,
) -> ! {
    // SAFETY: arguments in `x0`-`x2` per the ABI the module header names, `x18`
    // holding the TEB, the stack bounds and activation-stack word at
    // `TaskContext` fields at the `context_offsets` operands. AArch64 cannot
    // load into `sp` directly, hence the scratch `x9`; the mask
    // drops at most 15 unused bytes below the caller's `to.sp` and buys the
    // alignment AAPCS64 requires at the `blr`. The 32 bytes below `sp` are held
    // for parameter spills, as in `resume_trampoline`. `x0` is overwritten only
    // after the context pointer and bound words are consumed, `x9`/`x10` are
    // scratch, and `brk #1` traps an `entry` that returns.
    core::arch::naked_asm!(
        "ldr x9, [x0, #{ctx_sp}]",
        "and x9, x9, #0xfffffffffffffff0",
        "mov sp, x9",
        "sub sp, sp, #32",
        "ldr x9, [x0, #{ctx_stack_base}]",
        "str x9, [x18, #{teb_stack_base}]",
        "ldr x10, [x0, #{ctx_stack_limit}]",
        "str x10, [x18, #{teb_stack_limit}]",
        "ldr x9, [x0, #{ctx_stack_reservation}]",
        "str x9, [x18, #{teb_deallocation_stack}]",
        "ldr x9, [x0, #{ctx_activation_stack}]",
        "cmn x9, #{activation_stack_unset_negated}",
        "b.eq 2f",
        "str x9, [x18, #{teb_activation_stack}]",
        "2:",
        "mov x0, x2",
        "blr x1",
        "brk #1",
        ctx_sp = const context_offsets::SAVED_STACK_POINTER,
        ctx_stack_base = const context_offsets::STACK_BASE,
        ctx_stack_limit = const context_offsets::STACK_LIMIT,
        ctx_stack_reservation = const context_offsets::STACK_RESERVATION,
        ctx_activation_stack = const context_offsets::ACTIVATION_STACK,
        teb_stack_base = const TEB_STACK_BASE_OFFSET,
        teb_stack_limit = const TEB_STACK_LIMIT_OFFSET,
        teb_deallocation_stack = const TEB_DEALLOCATION_STACK_OFFSET,
        teb_activation_stack = const TEB_ACTIVATION_CONTEXT_STACK_OFFSET,
        activation_stack_unset_negated = const ACTIVATION_STACK_UNSET.wrapping_neg(),
    );
}

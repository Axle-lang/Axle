//! x86-64 Windows — the arm behind every `*-pc-windows-*` target.
//!
//! Two things separate this from the System V arm beside it.
//!
//! **A wider callee-saved set.** Win64 calls `rsi` and `rdi` callee-saved (the
//! System V ABI reserves them for arguments, so its routines may destroy them),
//! and it puts `xmm6`-`xmm15` in the same set — the only mainstream x86-64 ABI
//! that does. A switch that skipped either would hand the resuming context its
//! own registers back with a stranger's values in them, which is a miscompile
//! with no diagnostic at the point it happens.
//!
//! **The TIB describes the stack the OS will grow.** `NT_TIB.StackBase` and
//! `NT_TIB.StackLimit` are what the kernel reads when a fault lands on a guard
//! page: a task running on a stack those two words do not describe gets no
//! committed page and no stack-overflow detection — it gets an access
//! violation, and it gets it on the first deep call rather than at the switch.
//!
//! A third word joins them: `TEB.DeallocationStack` (`gs:[0x1478]`), the low
//! end of the reservation. The memory manager grows a stack by committing its
//! `PAGE_GUARD` page and guarding the next one down only while the faulting
//! address lies between that word and `StackBase`, and `StackLimit` is the
//! boundary it moves as it goes — so a stack described by two of the three
//! words is a stack the kernel does not recognise as one, and the first descent
//! past its initial commit ends the process.
//!
//! The three words therefore travel *on* the context, at `stack_base` /
//! `stack_limit` / `stack_reservation`, whose offsets the assembly takes from
//! `context_offsets` — since the outgoing bounds exist only in the live TIB. Each
//! routine saves the live TIB into `from` **first** and only then writes
//! `to`'s: in the other order the thread resumes believing it is on the stack
//! it just left, and fails on its first deep call, far from the switch.
//!
//! The stack-pointer load sits *between* the two, which is also the shortest
//! window in which `rsp` and the TIB disagree: an interrupt landing there would
//! fault against the stack the task is leaving. Nothing wider is needed, since
//! neither the `gs:` reads nor the writes into `from` touch the stack.
//!
//! The xmm slots are moved with `movups`, not `movaps`: the base is aligned on
//! both paths, but by arithmetic two other places own, and the unaligned form
//! costs nothing on an aligned address.
//!
//! **The activation-context stack travels too.** `TEB.ActivationContextStackPointer`
//! is a fourth word, kept at `activation_stack`. Foreign
//! code that activates a side-by-side context and suspends its task before
//! deactivating would otherwise let another task of the same thread pop the
//! wrong frame, so each task owns a stack (`activation_stack.rs`) and
//! the switch exchanges the pointer with the bounds. A context no switch has saved
//! into holds `ACTIVATION_STACK_UNSET` and carries none: the thread's own
//! pointer is left in place. Any saved word, zero included, is written back
//! exactly, which is what lets a carrier resume under the pointer it left.
//!
//! **The TEB words the switch leaves alone.** `SwitchToFiber` also trades the
//! fiber-local storage block and the fiber data pointer, and this switch trades
//! neither, because a task is not a fiber. Fiber-local storage stays the
//! thread's, as thread-local storage does: every task a thread carries shares
//! the C runtime's per-thread block, which is what a thread-shaped program
//! expects, and a block per task would be one only `DeleteFiber` knows how to
//! release. The stack guarantee is per thread by design — the fault path arms
//! it once for every stack the thread carries.

#[cfg(test)]
use super::NEG_RESUME_ALIGNMENT;
use super::{
    context_offsets, TaskContext, ACTIVATION_STACK_UNSET, RESUME_ALIGNMENT,
    TEB_ACTIVATION_CONTEXT_STACK_OFFSET, TEB_DEALLOCATION_STACK_OFFSET, TEB_STACK_BASE_OFFSET,
    TEB_STACK_LIMIT_OFFSET,
};

/// Words in the block [`axle_task_switch`] writes into a context and pops back
/// out of one: ten xmm registers, the control pair, the eight callee-saved
/// words, and the return address it returns through.
pub(crate) const CONTEXT_WORDS: usize = 30;

/// The shadow space a caller owes a callee above the return address — the four
/// slots `rcx`-`r9` may be spilled into. The resume trampoline carves it out
/// *below* the frame, because the frame sits at the very top of the stack and
/// the room this ABI asks for would otherwise fall off the end of the mapping.
const SHADOW_SPACE: usize = 32;

/// Bytes the ten saved xmm registers occupy at the bottom of the switch's frame.
const XMM_AREA_BYTES: usize = 10 * 16;

/// Frame offset of the saved `mxcsr`, right above the xmm area.
const MXCSR_SLOT: usize = XMM_AREA_BYTES;

/// Frame offset of the saved x87 control word, in the same word as `mxcsr`
/// four bytes on.
const FCW_SLOT: usize = MXCSR_SLOT + 4;

/// Bytes the switch carves below the pushed registers: the xmm area plus the
/// word holding the control pair.
const FRAME_BYTES: usize = XMM_AREA_BYTES + 8;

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
    /// The frame word the control pair sits in, above the ten xmm slots.
    const CONTROL_WORD: usize = 20;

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
    // values share one word because `stmxcsr` reads a `u32` at the frame's
    // control offset and `fnstcw` a `u16` at the four bytes past it —
    // little-endian, as this target is. The xmm slots come first and the eight
    // register words above the control pair, which is the order the restore
    // reads them in.
    unsafe {
        for i in 0..CONTROL_WORD {
            core::ptr::write(base.add(i), 0);
        }
        core::ptr::write(base.add(CONTROL_WORD), MXCSR_DEFAULT | (FCW_DEFAULT << 32));
        for i in CONTROL_WORD + 1..CONTEXT_WORDS - 1 {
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
/// with `rcx` set. The frame parks the entry and its argument above the context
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
    // `init_resume_context` wrote, and the resume left `rsp` at their base,
    // 16-byte aligned — the alignment this ABI requires immediately before a
    // `call`. The frame is flush with the reservation's top, so the shadow
    // space is carved below the two words — read first — rather than above,
    // off the end of the mapping.
    core::arch::naked_asm!(
        "mov rax, qword ptr [rsp]",
        "mov rcx, qword ptr [rsp + 8]",
        "sub rsp, {shadow}",
        "call rax",
        "ud2",
        shadow = const SHADOW_SPACE,
    );
}

/// Save the calling context into `from`, load `to`, and resume it.
///
/// Parameters arrive in `rcx` (`from`) and `rdx` (`to`); the body below reads
/// them as registers because a naked function cannot name its arguments.
///
/// On return the caller is running on `to`'s stack, this thread's TEB describes
/// it, and `from`'s four bound words (the three stack-extent words and the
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
    // arguments in `rcx` / `rdx`, the callee-saved set above, the TEB words at
    // the `TEB_*_OFFSET` constants on `gs`, and `TaskContext.sp` /
    // `.stack_base` / `.stack_limit` / `.stack_reservation` /
    // `.activation_stack` at the `context_offsets` operands. The frame written
    // is the frame the restore half reads: `XMM_AREA_BYTES` of xmm registers,
    // the control word, eight callee-saved words, then the return address.
    // `ACTIVATION_STACK_UNSET as isize` renders -1, which `cmp` encodes as a
    // sign-extended 32-bit immediate; the unsigned `usize::MAX` would not
    // assemble. `r10` / `r11` are the two scratch
    // registers this ABI leaves free, which is why the TIB words go through
    // them and not through a register the pops are about to restore; `rcx`
    // still holds `from` throughout, since only `rsp` is reloaded.
    core::arch::naked_asm!(
        // ── save ───────────────────────────────────────────────────────────
        "push rbp",
        "push rbx",
        "push rsi",
        "push rdi",
        "push r12",
        "push r13",
        "push r14",
        "push r15",
        "sub rsp, {frame_bytes}",
        "movups xmmword ptr [rsp], xmm6",
        "movups xmmword ptr [rsp + 16], xmm7",
        "movups xmmword ptr [rsp + 32], xmm8",
        "movups xmmword ptr [rsp + 48], xmm9",
        "movups xmmword ptr [rsp + 64], xmm10",
        "movups xmmword ptr [rsp + 80], xmm11",
        "movups xmmword ptr [rsp + 96], xmm12",
        "movups xmmword ptr [rsp + 112], xmm13",
        "movups xmmword ptr [rsp + 128], xmm14",
        "movups xmmword ptr [rsp + 144], xmm15",
        "stmxcsr dword ptr [rsp + {mxcsr_slot}]",
        "fnstcw word ptr [rsp + {fcw_slot}]",
        "mov qword ptr [rcx + {ctx_sp}], rsp",
        // ── restore on the target's stack ──────────────────────────────────
        // The outgoing bounds first, while this task is still on its own stack:
        // the writes that follow are what would otherwise destroy them.
        "mov r10, qword ptr gs:[{teb_stack_base}]",
        "mov qword ptr [rcx + {ctx_stack_base}], r10",
        "mov r11, qword ptr gs:[{teb_stack_limit}]",
        "mov qword ptr [rcx + {ctx_stack_limit}], r11",
        "mov r10, qword ptr gs:[{teb_deallocation_stack}]",
        "mov qword ptr [rcx + {ctx_stack_reservation}], r10",
        "mov r11, qword ptr gs:[{teb_activation_stack}]",
        "mov qword ptr [rcx + {ctx_activation_stack}], r11",
        // Then the stack, with the TIB rewrite right behind it: from here to the
        // TEB writes below, `rsp` is on a stack the TIB does not describe yet,
        // and that window is as short as the ordering allows.
        "mov rsp, qword ptr [rdx + {ctx_sp}]",
        "mov r10, qword ptr [rdx + {ctx_stack_base}]",
        "mov qword ptr gs:[{teb_stack_base}], r10",
        "mov r11, qword ptr [rdx + {ctx_stack_limit}]",
        "mov qword ptr gs:[{teb_stack_limit}], r11",
        "mov r10, qword ptr [rdx + {ctx_stack_reservation}]",
        "mov qword ptr gs:[{teb_deallocation_stack}], r10",
        // A context no switch has saved into carries no activation stack and
        // leaves the thread's own word in place; any saved word, a zero one
        // included, is written back exactly.
        "mov r11, qword ptr [rdx + {ctx_activation_stack}]",
        "cmp r11, {activation_stack_unset}",
        "je 2f",
        "mov qword ptr gs:[{teb_activation_stack}], r11",
        "2:",
        "movups xmm6, xmmword ptr [rsp]",
        "movups xmm7, xmmword ptr [rsp + 16]",
        "movups xmm8, xmmword ptr [rsp + 32]",
        "movups xmm9, xmmword ptr [rsp + 48]",
        "movups xmm10, xmmword ptr [rsp + 64]",
        "movups xmm11, xmmword ptr [rsp + 80]",
        "movups xmm12, xmmword ptr [rsp + 96]",
        "movups xmm13, xmmword ptr [rsp + 112]",
        "movups xmm14, xmmword ptr [rsp + 128]",
        "movups xmm15, xmmword ptr [rsp + 144]",
        "ldmxcsr dword ptr [rsp + {mxcsr_slot}]",
        "fldcw word ptr [rsp + {fcw_slot}]",
        "add rsp, {frame_bytes}",
        "pop r15",
        "pop r14",
        "pop r13",
        "pop r12",
        "pop rdi",
        "pop rsi",
        "pop rbx",
        "pop rbp",
        "ret",
        frame_bytes = const FRAME_BYTES,
        mxcsr_slot = const MXCSR_SLOT,
        fcw_slot = const FCW_SLOT,
        ctx_sp = const context_offsets::SAVED_STACK_POINTER,
        ctx_stack_base = const context_offsets::STACK_BASE,
        ctx_stack_limit = const context_offsets::STACK_LIMIT,
        ctx_stack_reservation = const context_offsets::STACK_RESERVATION,
        ctx_activation_stack = const context_offsets::ACTIVATION_STACK,
        teb_stack_base = const TEB_STACK_BASE_OFFSET,
        teb_stack_limit = const TEB_STACK_LIMIT_OFFSET,
        teb_deallocation_stack = const TEB_DEALLOCATION_STACK_OFFSET,
        teb_activation_stack = const TEB_ACTIVATION_CONTEXT_STACK_OFFSET,
        activation_stack_unset = const ACTIVATION_STACK_UNSET as isize,
    );
}

/// Load `to`'s stack and call `entry(arg)` on it, never returning to here.
///
/// Parameters arrive in `rcx` (`to`), `rdx` (`entry`) and `r8` (`arg`).
///
/// # Safety
///
/// `to.sp` must be the 16-byte-aligned top of a stack this thread owns and
/// nothing else is running on, with room for `entry`'s frame *and* the
/// `SHADOW_SPACE` bytes a Win64 caller owes its callee; `entry` must not
/// return; `to`'s three extent words must describe that stack, since they
/// become the TEB's before `entry` runs, and its `activation_stack` must be
/// `ACTIVATION_STACK_UNSET` or the address of a live `ACTIVATION_CONTEXT_STACK`.
/// Nothing saves the live TIB: this routine never comes back.
#[cfg(test)]
#[unsafe(naked)]
pub(crate) unsafe extern "C" fn axle_task_enter(
    _to: *const TaskContext,
    _entry: extern "C" fn(*mut u8),
    _arg: *mut u8,
) -> ! {
    // SAFETY: arguments in `rcx` / `rdx` / `r8` per the ABI named in the module
    // header, the TEB words at the `TEB_*_OFFSET` constants on `gs`, the stack
    // bounds and activation-stack word at the `context_offsets` operands. The
    // mask drops at most 15 unused bytes below the caller's `to.sp`
    // and buys the alignment this ABI requires before a `call`; `SHADOW_SPACE`
    // is then taken for the callee's spills. `rcx` is loaded from `r8` only
    // once `[rcx]` and the bound words are consumed, and `ud2` traps an
    // `entry` that returns.
    core::arch::naked_asm!(
        "mov rsp, qword ptr [rcx + {ctx_sp}]",
        "and rsp, {neg}",
        "mov r10, qword ptr [rcx + {ctx_stack_base}]",
        "mov qword ptr gs:[{teb_stack_base}], r10",
        "mov r11, qword ptr [rcx + {ctx_stack_limit}]",
        "mov qword ptr gs:[{teb_stack_limit}], r11",
        "mov r10, qword ptr [rcx + {ctx_stack_reservation}]",
        "mov qword ptr gs:[{teb_deallocation_stack}], r10",
        "mov r11, qword ptr [rcx + {ctx_activation_stack}]",
        "cmp r11, {activation_stack_unset}",
        "je 2f",
        "mov qword ptr gs:[{teb_activation_stack}], r11",
        "2:",
        "sub rsp, {shadow}",
        "mov rcx, r8",
        "call rdx",
        "ud2",
        shadow = const SHADOW_SPACE,
        neg = const NEG_RESUME_ALIGNMENT,
        ctx_sp = const context_offsets::SAVED_STACK_POINTER,
        ctx_stack_base = const context_offsets::STACK_BASE,
        ctx_stack_limit = const context_offsets::STACK_LIMIT,
        ctx_stack_reservation = const context_offsets::STACK_RESERVATION,
        ctx_activation_stack = const context_offsets::ACTIVATION_STACK,
        teb_stack_base = const TEB_STACK_BASE_OFFSET,
        teb_stack_limit = const TEB_STACK_LIMIT_OFFSET,
        teb_deallocation_stack = const TEB_DEALLOCATION_STACK_OFFSET,
        teb_activation_stack = const TEB_ACTIVATION_CONTEXT_STACK_OFFSET,
        activation_stack_unset = const ACTIVATION_STACK_UNSET as isize,
    );
}

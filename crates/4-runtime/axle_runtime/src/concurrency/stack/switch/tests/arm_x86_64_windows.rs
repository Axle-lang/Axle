//! The x86_64 windows arm of the switch tests: the register probes and the
//! raw `asm!` helpers that only this ABI can run.

use crate::stack::switch::tests::{GARBAGE, PATTERN};
use crate::stack::switch::{
    TaskContext, TEB_ACTIVATION_CONTEXT_STACK_OFFSET, TEB_DEALLOCATION_STACK_OFFSET,
    TEB_STACK_BASE_OFFSET, TEB_STACK_LIMIT_OFFSET,
};

const MXCSR_PROBE: usize = 0x5f80;
const FCW_PROBE: usize = 0x0b7f;
const MXCSR_DEFAULT: usize = 0x1f80;
const FCW_DEFAULT: usize = 0x037f;

/// The activation-context stack pointer the OS currently holds for this
/// thread: `TEB.ActivationContextStackPointer`.
pub(super) fn live_activation_stack() -> usize {
    let word: usize;
    // SAFETY: reads a word of the current thread's TEB at the offset the
    // structure defines for `ActivationContextStackPointer`.
    unsafe {
        core::arch::asm!(
            "mov {}, qword ptr gs:[{offset}]",
            out(reg) word,
            offset = const TEB_ACTIVATION_CONTEXT_STACK_OFFSET,
            options(nostack, preserves_flags)
        );
    }
    word
}

/// Overwrite the activation-context stack pointer of this thread.
///
/// # Safety
///
/// The caller restores the word it replaced before anything that reaches the
/// loader runs on this thread — a thread exit included.
pub(super) unsafe fn set_live_activation_stack(word: usize) {
    // SAFETY: writes the one TEB word the contract above names; the caller
    // owns restoring it.
    unsafe {
        core::arch::asm!(
            "mov qword ptr gs:[{offset}], {}",
            in(reg) word,
            offset = const TEB_ACTIVATION_CONTEXT_STACK_OFFSET,
            options(nostack, preserves_flags)
        );
    }
}

pub(super) fn current_sp() -> usize {
    let sp: usize;
    // SAFETY: reads `rsp`; touches no memory and leaves no flags.
    unsafe { core::arch::asm!("mov {}, rsp", out(reg) sp, options(nostack, nomem)) };
    sp
}

/// The high address the OS currently holds for this thread's stack.
pub(super) fn live_stack_base() -> usize {
    let base: usize;
    // SAFETY: reads `NT_TIB.StackBase` of the current thread. `gs` is the
    // segment the OS keeps the TIB on and the offset is the structure's own.
    unsafe {
        core::arch::asm!(
            "mov {}, qword ptr gs:[{offset}]",
            out(reg) base,
            offset = const TEB_STACK_BASE_OFFSET,
            options(nostack, preserves_flags)
        );
    }
    base
}

/// The low address the OS currently holds for this thread's stack.
pub(super) fn live_stack_limit() -> usize {
    let limit: usize;
    // SAFETY: as `live_stack_base`, one word later in the same structure.
    unsafe {
        core::arch::asm!(
            "mov {}, qword ptr gs:[{offset}]",
            out(reg) limit,
            offset = const TEB_STACK_LIMIT_OFFSET,
            options(nostack, preserves_flags)
        );
    }
    limit
}

/// The reservation base the OS currently holds for this thread's stack —
/// `TEB.DeallocationStack`.
pub(super) fn live_stack_reservation() -> usize {
    let reservation: usize;
    // SAFETY: reads a word of the current thread's TEB at the offset the
    // structure defines for `DeallocationStack`.
    unsafe {
        core::arch::asm!(
            "mov {}, qword ptr gs:[{offset}]",
            out(reg) reservation,
            offset = const TEB_DEALLOCATION_STACK_OFFSET,
            options(nostack, preserves_flags)
        );
    }
    reservation
}

/// `from` and `to` arrive in `rcx` and `rdx`.
///
/// As on the System V arm, the caller's callee-saved values — `xmm6`-`xmm15`
/// included — are saved on entry and restored before `ret`.
///
/// # Safety
///
/// `from` must be a live `TaskContext` this thread may write and `to` a
/// context whose `sp` a call to `lay_resume` produced.
#[unsafe(naked)]
pub(super) unsafe extern "C" fn probe(_from: *mut TaskContext, _to: *const TaskContext) -> u64 {
    // SAFETY: the body never overwrites `rcx`/`rdx` before the call, and
    // `rax`/`rcx` are volatile under this ABI — the only registers it uses
    // besides the ones it is measuring. The 296 bytes below `rsp` hold the
    // 32 of shadow space a callee may spill its arguments into at 0, the
    // caller's own control words and registers at 32-264, the probe's
    // control words at 264, and put `rsp` at 0 mod 16 for the call. Bits
    // 0-7 are the integer registers in frame order — `rbx`, `rbp`, `r12`,
    // `r13`, `r14`, `r15`, `rsi`, `rdi` — 8-17 are `xmm6`-`xmm15`, 18 and
    // 19 the control words. Each xmm register holds the pattern in both
    // of its halves and both are compared: Win64 makes all 128 bits
    // callee-saved, and a switch that moved only the low half with
    // `movsd` / `movq` would pass a check that read the low half alone.
    // `xmm0` is volatile and is the scratch the high half is read through.
    core::arch::naked_asm!(
        "sub rsp, 296",
        "stmxcsr dword ptr [rsp + 32]",
        "fnstcw word ptr [rsp + 36]",
        "mov qword ptr [rsp + 40], rbx",
        "mov qword ptr [rsp + 48], rbp",
        "mov qword ptr [rsp + 56], rdi",
        "mov qword ptr [rsp + 64], rsi",
        "mov qword ptr [rsp + 72], r12",
        "mov qword ptr [rsp + 80], r13",
        "mov qword ptr [rsp + 88], r14",
        "mov qword ptr [rsp + 96], r15",
        "movdqu xmmword ptr [rsp + 104], xmm6",
        "movdqu xmmword ptr [rsp + 120], xmm7",
        "movdqu xmmword ptr [rsp + 136], xmm8",
        "movdqu xmmword ptr [rsp + 152], xmm9",
        "movdqu xmmword ptr [rsp + 168], xmm10",
        "movdqu xmmword ptr [rsp + 184], xmm11",
        "movdqu xmmword ptr [rsp + 200], xmm12",
        "movdqu xmmword ptr [rsp + 216], xmm13",
        "movdqu xmmword ptr [rsp + 232], xmm14",
        "movdqu xmmword ptr [rsp + 248], xmm15",
        "mov dword ptr [rsp + 264], {MXCSR_PROBE}",
        "ldmxcsr dword ptr [rsp + 264]",
        "mov word ptr [rsp + 268], {FCW_PROBE}",
        "fldcw word ptr [rsp + 268]",
        "mov rax, {PATTERN}",
        "movq xmm6, rax",
        "punpcklqdq xmm6, xmm6",
        "movq xmm7, rax",
        "punpcklqdq xmm7, xmm7",
        "movq xmm8, rax",
        "punpcklqdq xmm8, xmm8",
        "movq xmm9, rax",
        "punpcklqdq xmm9, xmm9",
        "movq xmm10, rax",
        "punpcklqdq xmm10, xmm10",
        "movq xmm11, rax",
        "punpcklqdq xmm11, xmm11",
        "movq xmm12, rax",
        "punpcklqdq xmm12, xmm12",
        "movq xmm13, rax",
        "punpcklqdq xmm13, xmm13",
        "movq xmm14, rax",
        "punpcklqdq xmm14, xmm14",
        "movq xmm15, rax",
        "punpcklqdq xmm15, xmm15",
        "mov rbx, {PATTERN}",
        "mov rbp, {PATTERN}",
        "mov rsi, {PATTERN}",
        "mov rdi, {PATTERN}",
        "mov r12, {PATTERN}",
        "mov r13, {PATTERN}",
        "mov r14, {PATTERN}",
        "mov r15, {PATTERN}",
        "call {sw}",
        "xor eax, eax",
        "cmp rbx, {PATTERN}",
        "je 1f",
        "or eax, 0x1",
        "1:",
        "cmp rbp, {PATTERN}",
        "je 2f",
        "or eax, 0x2",
        "2:",
        "cmp r12, {PATTERN}",
        "je 3f",
        "or eax, 0x4",
        "3:",
        "cmp r13, {PATTERN}",
        "je 4f",
        "or eax, 0x8",
        "4:",
        "cmp r14, {PATTERN}",
        "je 5f",
        "or eax, 0x10",
        "5:",
        "cmp r15, {PATTERN}",
        "je 6f",
        "or eax, 0x20",
        "6:",
        "cmp rsi, {PATTERN}",
        "je 7f",
        "or eax, 0x40",
        "7:",
        "cmp rdi, {PATTERN}",
        "je 8f",
        "or eax, 0x80",
        "8:",
        "movq rcx, xmm6",
        "cmp rcx, {PATTERN}",
        "jne 390f",
        "pshufd xmm0, xmm6, 0x4e",
        "movq rcx, xmm0",
        "cmp rcx, {PATTERN}",
        "je 9f",
        "390:",
        "or eax, 0x100",
        "9:",
        "movq rcx, xmm7",
        "cmp rcx, {PATTERN}",
        "jne 3100f",
        "pshufd xmm0, xmm7, 0x4e",
        "movq rcx, xmm0",
        "cmp rcx, {PATTERN}",
        "je 10f",
        "3100:",
        "or eax, 0x200",
        "10:",
        "movq rcx, xmm8",
        "cmp rcx, {PATTERN}",
        "jne 3110f",
        "pshufd xmm0, xmm8, 0x4e",
        "movq rcx, xmm0",
        "cmp rcx, {PATTERN}",
        "je 11f",
        "3110:",
        "or eax, 0x400",
        "11:",
        "movq rcx, xmm9",
        "cmp rcx, {PATTERN}",
        "jne 3120f",
        "pshufd xmm0, xmm9, 0x4e",
        "movq rcx, xmm0",
        "cmp rcx, {PATTERN}",
        "je 12f",
        "3120:",
        "or eax, 0x800",
        "12:",
        "movq rcx, xmm10",
        "cmp rcx, {PATTERN}",
        "jne 3130f",
        "pshufd xmm0, xmm10, 0x4e",
        "movq rcx, xmm0",
        "cmp rcx, {PATTERN}",
        "je 13f",
        "3130:",
        "or eax, 0x1000",
        "13:",
        "movq rcx, xmm11",
        "cmp rcx, {PATTERN}",
        "jne 3140f",
        "pshufd xmm0, xmm11, 0x4e",
        "movq rcx, xmm0",
        "cmp rcx, {PATTERN}",
        "je 14f",
        "3140:",
        "or eax, 0x2000",
        "14:",
        "movq rcx, xmm12",
        "cmp rcx, {PATTERN}",
        "jne 3150f",
        "pshufd xmm0, xmm12, 0x4e",
        "movq rcx, xmm0",
        "cmp rcx, {PATTERN}",
        "je 15f",
        "3150:",
        "or eax, 0x4000",
        "15:",
        "movq rcx, xmm13",
        "cmp rcx, {PATTERN}",
        "jne 3160f",
        "pshufd xmm0, xmm13, 0x4e",
        "movq rcx, xmm0",
        "cmp rcx, {PATTERN}",
        "je 16f",
        "3160:",
        "or eax, 0x8000",
        "16:",
        "movq rcx, xmm14",
        "cmp rcx, {PATTERN}",
        "jne 3170f",
        "pshufd xmm0, xmm14, 0x4e",
        "movq rcx, xmm0",
        "cmp rcx, {PATTERN}",
        "je 17f",
        "3170:",
        "or eax, 0x10000",
        "17:",
        "movq rcx, xmm15",
        "cmp rcx, {PATTERN}",
        "jne 3180f",
        "pshufd xmm0, xmm15, 0x4e",
        "movq rcx, xmm0",
        "cmp rcx, {PATTERN}",
        "je 18f",
        "3180:",
        "or eax, 0x20000",
        "18:",
        "stmxcsr dword ptr [rsp + 264]",
        "cmp dword ptr [rsp + 264], {MXCSR_PROBE}",
        "je 19f",
        "or eax, 0x40000",
        "19:",
        "fnstcw word ptr [rsp + 268]",
        "movzx ecx, word ptr [rsp + 268]",
        "cmp ecx, {FCW_PROBE}",
        "je 20f",
        "or eax, 0x80000",
        "20:",
        "ldmxcsr dword ptr [rsp + 32]",
        "fldcw word ptr [rsp + 36]",
        "mov rbx, qword ptr [rsp + 40]",
        "mov rbp, qword ptr [rsp + 48]",
        "mov rdi, qword ptr [rsp + 56]",
        "mov rsi, qword ptr [rsp + 64]",
        "mov r12, qword ptr [rsp + 72]",
        "mov r13, qword ptr [rsp + 80]",
        "mov r14, qword ptr [rsp + 88]",
        "mov r15, qword ptr [rsp + 96]",
        "movdqu xmm6, xmmword ptr [rsp + 104]",
        "movdqu xmm7, xmmword ptr [rsp + 120]",
        "movdqu xmm8, xmmword ptr [rsp + 136]",
        "movdqu xmm9, xmmword ptr [rsp + 152]",
        "movdqu xmm10, xmmword ptr [rsp + 168]",
        "movdqu xmm11, xmmword ptr [rsp + 184]",
        "movdqu xmm12, xmmword ptr [rsp + 200]",
        "movdqu xmm13, xmmword ptr [rsp + 216]",
        "movdqu xmm14, xmmword ptr [rsp + 232]",
        "movdqu xmm15, xmmword ptr [rsp + 248]",
        "add rsp, 296",
        "ret",
        PATTERN = const PATTERN,
        MXCSR_PROBE = const MXCSR_PROBE,
        FCW_PROBE = const FCW_PROBE,
        sw = sym crate::stack::switch::axle_task_switch,
    );
}

/// The second context's first instruction.
///
/// # Safety
///
/// Reached only through the trampoline of a frame `init_resume_context`
/// wrote, with `rcx` holding a live `ReturnArgs` and `rsp` 8 mod 16.
#[unsafe(naked)]
pub(super) unsafe extern "C" fn clobber_entry(_arg: *mut u8) {
    // SAFETY: `rcx` is the entry argument the resume trampoline loaded,
    // holding a `ReturnArgs` the caller keeps alive; `rax` is the scratch
    // the two reads go through, and each register is written only after
    // the base has been consumed. The overwrites are the point of this
    // entry. The 56 bytes below `rsp` are the callee's shadow space plus
    // the control words, and put `rsp` at 0 mod 16 for the call. `ud2` is a
    // defined trap.
    core::arch::naked_asm!(
        "mov rax, rcx",
        "mov rdx, qword ptr [rax + 8]",
        "mov rcx, qword ptr [rax]",
        "mov eax, {GARBAGE}",
        "movq xmm6, rax",
        "movq xmm7, rax",
        "movq xmm8, rax",
        "movq xmm9, rax",
        "movq xmm10, rax",
        "movq xmm11, rax",
        "movq xmm12, rax",
        "movq xmm13, rax",
        "movq xmm14, rax",
        "movq xmm15, rax",
        "mov rbx, {GARBAGE}",
        "mov rbp, {GARBAGE}",
        "mov rsi, {GARBAGE}",
        "mov rdi, {GARBAGE}",
        "mov r12, {GARBAGE}",
        "mov r13, {GARBAGE}",
        "mov r14, {GARBAGE}",
        "mov r15, {GARBAGE}",
        "sub rsp, 56",
        "mov dword ptr [rsp + 32], {MXCSR_DEFAULT}",
        "ldmxcsr dword ptr [rsp + 32]",
        "mov word ptr [rsp + 36], {FCW_DEFAULT}",
        "fldcw word ptr [rsp + 36]",
        "call {sw}",
        "ud2",
        GARBAGE = const GARBAGE,
        MXCSR_DEFAULT = const MXCSR_DEFAULT,
        FCW_DEFAULT = const FCW_DEFAULT,
        sw = sym crate::stack::switch::axle_task_switch,
    );
}

/// The bridge's first instruction: load `enter`'s three arguments out of the
/// frame and enter the task under test.
///
/// # Safety
///
/// Reached only through the trampoline of a frame `init_resume_context`
/// wrote, with `rcx` holding a live `EnterArgs`.
#[unsafe(naked)]
pub(super) unsafe extern "C" fn bridge_entry(_arg: *mut u8) {
    // SAFETY: `rcx` is the entry argument the resume trampoline loaded,
    // holding an `EnterArgs` the caller keeps alive; `rax` is the scratch
    // the reads go through, and each argument register is written only
    // after the base has been consumed. The 40 bytes below `rsp` are the
    // callee's shadow space plus the 8 that put `rsp` at 0 mod 16 for the
    // call. `ud2` is a defined trap.
    core::arch::naked_asm!(
        "mov rax, rcx",
        "mov r8, qword ptr [rax + 16]",
        "mov rdx, qword ptr [rax + 8]",
        "mov rcx, qword ptr [rax]",
        "sub rsp, 40",
        "call {enter}",
        "ud2",
        enter = sym crate::stack::switch::axle_task_enter,
    );
}

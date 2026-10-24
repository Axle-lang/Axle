//! The x86_64 unix arm of the switch tests: the register probes and the
//! raw `asm!` helpers that only this ABI can run.

use crate::stack::switch::tests::{GARBAGE, PATTERN};
use crate::stack::switch::TaskContext;

/// The x86 control words this arm's probe installs to prove they are saved:
/// the default mnemonics with the rounding mode moved, so the check is read
/// back as a value and not as "unchanged in the low bits".
const MXCSR_PROBE: usize = 0x5f80;
const FCW_PROBE: usize = 0x0b7f;
const MXCSR_DEFAULT: usize = 0x1f80;
const FCW_DEFAULT: usize = 0x037f;

pub(super) fn current_sp() -> usize {
    let sp: usize;
    // SAFETY: reads `rsp` into a register the compiler chose; touches no
    // memory and leaves no flags, which is what `nostack`/`nomem` claim.
    unsafe { core::arch::asm!("mov {}, rsp", out(reg) sp, options(nostack, nomem)) };
    sp
}

/// `from` and `to` arrive in `rdi` and `rsi`.
///
/// The caller's values in the measured callee-saved registers are saved on
/// entry and restored before `ret`, so the measurement never reaches the
/// caller as data.
///
/// # Safety
///
/// `from` must be a live `TaskContext` this thread may write and `to` a
/// context whose `sp` a call to `lay_resume` produced.
#[unsafe(naked)]
pub(super) unsafe extern "C" fn probe(_from: *mut TaskContext, _to: *const TaskContext) -> u64 {
    // SAFETY: the body never overwrites `rdi`/`rsi` before the call.
    // The 72 bytes below `rsp` hold the caller's control words and
    // callee-saved registers at 0-48, the probe's own control words at 56,
    // and put `rsp` at 0 mod 16 immediately before the call, which is what
    // this ABI requires there. `{PATTERN}` is positive and fits in 32 bits,
    // so `mov` and `cmp` encode the same word in both directions. Bits 18
    // and 19 of the result are the control words; 0-5 are the registers,
    // in frame order.
    core::arch::naked_asm!(
        "sub rsp, 72",
        "stmxcsr dword ptr [rsp]",
        "fnstcw word ptr [rsp + 4]",
        "mov qword ptr [rsp + 8], rbx",
        "mov qword ptr [rsp + 16], rbp",
        "mov qword ptr [rsp + 24], r12",
        "mov qword ptr [rsp + 32], r13",
        "mov qword ptr [rsp + 40], r14",
        "mov qword ptr [rsp + 48], r15",
        "mov dword ptr [rsp + 56], {MXCSR_PROBE}",
        "ldmxcsr dword ptr [rsp + 56]",
        "mov word ptr [rsp + 60], {FCW_PROBE}",
        "fldcw word ptr [rsp + 60]",
        "mov rbx, {PATTERN}",
        "mov rbp, {PATTERN}",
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
        "stmxcsr dword ptr [rsp + 56]",
        "cmp dword ptr [rsp + 56], {MXCSR_PROBE}",
        "je 7f",
        "or eax, 0x40000",
        "7:",
        "fnstcw word ptr [rsp + 56]",
        "movzx ecx, word ptr [rsp + 56]",
        "cmp ecx, {FCW_PROBE}",
        "je 8f",
        "or eax, 0x80000",
        "8:",
        "ldmxcsr dword ptr [rsp]",
        "fldcw word ptr [rsp + 4]",
        "mov rbx, qword ptr [rsp + 8]",
        "mov rbp, qword ptr [rsp + 16]",
        "mov r12, qword ptr [rsp + 24]",
        "mov r13, qword ptr [rsp + 32]",
        "mov r14, qword ptr [rsp + 40]",
        "mov r15, qword ptr [rsp + 48]",
        "add rsp, 72",
        "ret",
        PATTERN = const PATTERN,
        MXCSR_PROBE = const MXCSR_PROBE,
        FCW_PROBE = const FCW_PROBE,
        sw = sym crate::stack::switch::axle_task_switch,
    );
}

/// The second context's first instruction: read its arguments out of the
/// frame, overwrite every callee-saved register with [`GARBAGE`] and the
/// control words with the defaults, then switch back.
///
/// # Safety
///
/// Reached only through the trampoline of a frame `init_resume_context`
/// wrote, with `rdi` holding a live `ReturnArgs` and `rsp` 8 mod 16.
#[unsafe(naked)]
pub(super) unsafe extern "C" fn clobber_entry(_arg: *mut u8) {
    // SAFETY: `rdi` is the entry argument the resume trampoline loaded,
    // holding a `ReturnArgs` the caller keeps alive; its two fields are
    // read into the switch's argument registers before anything overwrites
    // them, and `rax` is the scratch the reads go through. The overwrites
    // are the point of this entry: without them a broken save or restore
    // could return a value that happened to match. The 24 bytes below `rsp`
    // hold the control words and put `rsp` at 0 mod 16 for the call. `ud2`
    // is a defined trap — this context is only ever resumed through the
    // frame it leaves.
    core::arch::naked_asm!(
        "mov rax, rdi",
        "mov rsi, qword ptr [rax + 8]",
        "mov rdi, qword ptr [rax]",
        "mov rbx, {GARBAGE}",
        "mov rbp, {GARBAGE}",
        "mov r12, {GARBAGE}",
        "mov r13, {GARBAGE}",
        "mov r14, {GARBAGE}",
        "mov r15, {GARBAGE}",
        "sub rsp, 24",
        "mov dword ptr [rsp], {MXCSR_DEFAULT}",
        "ldmxcsr dword ptr [rsp]",
        "mov word ptr [rsp + 4], {FCW_DEFAULT}",
        "fldcw word ptr [rsp + 4]",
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
/// wrote, with `rdi` holding a live `EnterArgs`.
#[unsafe(naked)]
pub(super) unsafe extern "C" fn bridge_entry(_arg: *mut u8) {
    // SAFETY: `rdi` is the entry argument the resume trampoline loaded,
    // holding an `EnterArgs` the caller keeps alive; `rax` is the scratch
    // the three reads go through, and each register is written only after
    // the base it is read from has been consumed. The 8 bytes taken below
    // `rsp` put it at 0 mod 16 for the call. `enter` never returns, so
    // `ud2` is reached only by a contract violation.
    core::arch::naked_asm!(
        "mov rax, rdi",
        "mov rdx, qword ptr [rax + 16]",
        "mov rsi, qword ptr [rax + 8]",
        "mov rdi, qword ptr [rax]",
        "sub rsp, 8",
        "call {enter}",
        "ud2",
        enter = sym crate::stack::switch::axle_task_enter,
    );
}

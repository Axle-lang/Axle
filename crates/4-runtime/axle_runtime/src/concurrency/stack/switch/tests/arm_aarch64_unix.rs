//! The aarch64 unix arm of the switch tests: the register probes and the
//! raw `asm!` helpers that only this ABI can run.

use crate::stack::switch::tests::{GARBAGE, PATTERN};
use crate::stack::switch::TaskContext;

/// The FP control bit this arm's probe installs to prove `fpcr` is saved:
/// flush-to-zero, which is settable at EL0 and touches no arithmetic this
/// test performs. `fpsr` gets an exception flag, which is its own kind of
/// writable state.
const FPCR_PROBE: usize = 0x0100_0000;
const FPSR_PROBE: usize = 1;

pub(super) fn current_sp() -> usize {
    let sp: usize;
    // SAFETY: reads `sp`; touches no memory and leaves no flags.
    unsafe { core::arch::asm!("mov {}, sp", out(reg) sp, options(nostack, nomem)) };
    sp
}

/// `from` and `to` arrive in `x0` and `x1`.
///
/// # Safety
///
/// `from` must be a live `TaskContext` this thread may write and `to` a
/// context whose `sp` a call to `lay_resume` produced.
#[unsafe(naked)]
pub(super) unsafe extern "C" fn probe(_from: *mut TaskContext, _to: *const TaskContext) -> u64 {
    // SAFETY: the 176 bytes below `sp` hold the caller's `x19`-`x30`,
    // `fpcr`/`fpsr` and `d8`-`d15` — the registers this body fills with
    // the pattern, which the ABI promises the caller survive the call —
    // and keep `sp` 16-byte aligned at every instruction. They are put back
    // before `ret`, so the measurement never reaches the caller as data.
    // `x0` and `x1` still hold the switch's arguments at the `bl`;
    // `x9`-`x11` are scratch and are dead by the time the register checks
    // read them. Bits 0-10 are `x19`-`x29`, 11-18 are `d8`-`d15`,
    // 19 and 20 the FP control registers.
    core::arch::naked_asm!(
        "sub sp, sp, #176",
        "stp x19, x20, [sp, #0]",
        "stp x21, x22, [sp, #16]",
        "stp x23, x24, [sp, #32]",
        "stp x25, x26, [sp, #48]",
        "stp x27, x28, [sp, #64]",
        "stp x29, x30, [sp, #80]",
        "mrs x9, fpcr",
        "mrs x10, fpsr",
        "stp x9, x10, [sp, #96]",
        "stp d8, d9, [sp, #112]",
        "stp d10, d11, [sp, #128]",
        "stp d12, d13, [sp, #144]",
        "stp d14, d15, [sp, #160]",
        "mov x19, {PATTERN}",
        "mov x20, {PATTERN}",
        "mov x21, {PATTERN}",
        "mov x22, {PATTERN}",
        "mov x23, {PATTERN}",
        "mov x24, {PATTERN}",
        "mov x25, {PATTERN}",
        "mov x26, {PATTERN}",
        "mov x27, {PATTERN}",
        "mov x28, {PATTERN}",
        "mov x29, {PATTERN}",
        "mov x9, {PATTERN}",
        "fmov d8, x9",
        "fmov d9, x9",
        "fmov d10, x9",
        "fmov d11, x9",
        "fmov d12, x9",
        "fmov d13, x9",
        "fmov d14, x9",
        "fmov d15, x9",
        "mov x9, {FPCR_PROBE}",
        "msr fpcr, x9",
        "mov x9, {FPSR_PROBE}",
        "msr fpsr, x9",
        "bl {sw}",
        "mov x0, #0",
        "cmp x19, {PATTERN}",
        "b.eq 1f",
        "orr x0, x0, #0x1",
        "1:",
        "cmp x20, {PATTERN}",
        "b.eq 2f",
        "orr x0, x0, #0x2",
        "2:",
        "cmp x21, {PATTERN}",
        "b.eq 3f",
        "orr x0, x0, #0x4",
        "3:",
        "cmp x22, {PATTERN}",
        "b.eq 4f",
        "orr x0, x0, #0x8",
        "4:",
        "cmp x23, {PATTERN}",
        "b.eq 5f",
        "orr x0, x0, #0x10",
        "5:",
        "cmp x24, {PATTERN}",
        "b.eq 6f",
        "orr x0, x0, #0x20",
        "6:",
        "cmp x25, {PATTERN}",
        "b.eq 7f",
        "orr x0, x0, #0x40",
        "7:",
        "cmp x26, {PATTERN}",
        "b.eq 8f",
        "orr x0, x0, #0x80",
        "8:",
        "cmp x27, {PATTERN}",
        "b.eq 9f",
        "orr x0, x0, #0x100",
        "9:",
        "cmp x28, {PATTERN}",
        "b.eq 10f",
        "orr x0, x0, #0x200",
        "10:",
        "cmp x29, {PATTERN}",
        "b.eq 11f",
        "orr x0, x0, #0x400",
        "11:",
        "fmov x10, d8",
        "cmp x10, {PATTERN}",
        "b.eq 12f",
        "orr x0, x0, #0x800",
        "12:",
        "fmov x10, d9",
        "cmp x10, {PATTERN}",
        "b.eq 13f",
        "orr x0, x0, #0x1000",
        "13:",
        "fmov x10, d10",
        "cmp x10, {PATTERN}",
        "b.eq 14f",
        "orr x0, x0, #0x2000",
        "14:",
        "fmov x10, d11",
        "cmp x10, {PATTERN}",
        "b.eq 15f",
        "orr x0, x0, #0x4000",
        "15:",
        "fmov x10, d12",
        "cmp x10, {PATTERN}",
        "b.eq 16f",
        "orr x0, x0, #0x8000",
        "16:",
        "fmov x10, d13",
        "cmp x10, {PATTERN}",
        "b.eq 17f",
        "orr x0, x0, #0x10000",
        "17:",
        "fmov x10, d14",
        "cmp x10, {PATTERN}",
        "b.eq 18f",
        "orr x0, x0, #0x20000",
        "18:",
        "fmov x10, d15",
        "cmp x10, {PATTERN}",
        "b.eq 19f",
        "orr x0, x0, #0x40000",
        "19:",
        "mrs x10, fpcr",
        "mov x11, {FPCR_PROBE}",
        "cmp x10, x11",
        "b.eq 20f",
        "orr x0, x0, #0x80000",
        "20:",
        "mrs x10, fpsr",
        "cmp x10, {FPSR_PROBE}",
        "b.eq 21f",
        "orr x0, x0, #0x100000",
        "21:",
        "ldp x9, x10, [sp, #96]",
        "msr fpcr, x9",
        "msr fpsr, x10",
        "ldp d8, d9, [sp, #112]",
        "ldp d10, d11, [sp, #128]",
        "ldp d12, d13, [sp, #144]",
        "ldp d14, d15, [sp, #160]",
        "ldp x19, x20, [sp, #0]",
        "ldp x21, x22, [sp, #16]",
        "ldp x23, x24, [sp, #32]",
        "ldp x25, x26, [sp, #48]",
        "ldp x27, x28, [sp, #64]",
        "ldp x29, x30, [sp, #80]",
        "add sp, sp, #176",
        "ret",
        PATTERN = const PATTERN,
        FPCR_PROBE = const FPCR_PROBE,
        FPSR_PROBE = const FPSR_PROBE,
        sw = sym crate::stack::switch::axle_task_switch,
    );
}

/// The second context's first instruction.
///
/// # Safety
///
/// Reached only through the trampoline of a frame `init_resume_context`
/// wrote, with `x0` holding a live `ReturnArgs`.
#[unsafe(naked)]
pub(super) unsafe extern "C" fn clobber_entry(_arg: *mut u8) {
    // SAFETY: `x0` is the entry argument the resume trampoline loaded,
    // holding a `ReturnArgs` the caller keeps alive. The two loads read it
    // back to front, so `x0` still holds the base when the last one runs.
    // `sp` needs no adjustment: AAPCS64 keeps it 16-aligned through the
    // frame this entry never builds. `brk #1` is a defined trap.
    core::arch::naked_asm!(
        "ldr x1, [x0, #8]",
        "ldr x0, [x0]",
        "mov x19, {GARBAGE}",
        "mov x20, {GARBAGE}",
        "mov x21, {GARBAGE}",
        "mov x22, {GARBAGE}",
        "mov x23, {GARBAGE}",
        "mov x24, {GARBAGE}",
        "mov x25, {GARBAGE}",
        "mov x26, {GARBAGE}",
        "mov x27, {GARBAGE}",
        "mov x28, {GARBAGE}",
        "mov x29, {GARBAGE}",
        "mov x9, {GARBAGE}",
        "fmov d8, x9",
        "fmov d9, x9",
        "fmov d10, x9",
        "fmov d11, x9",
        "fmov d12, x9",
        "fmov d13, x9",
        "fmov d14, x9",
        "fmov d15, x9",
        "msr fpcr, xzr",
        "msr fpsr, xzr",
        "bl {sw}",
        "brk #1",
        GARBAGE = const GARBAGE,
        sw = sym crate::stack::switch::axle_task_switch,
    );
}

/// The bridge's first instruction: load `enter`'s three arguments out of the
/// frame and enter the task under test.
///
/// # Safety
///
/// Reached only through the trampoline of a frame `init_resume_context`
/// wrote, with `x0` holding a live `EnterArgs`.
#[unsafe(naked)]
pub(super) unsafe extern "C" fn bridge_entry(_arg: *mut u8) {
    // SAFETY: `x0` is the entry argument the resume trampoline loaded,
    // holding an `EnterArgs` the caller keeps alive; its three fields go into
    // the argument registers `enter` reads, read back to front so `x0` still
    // holds the base when the last one runs. `brk #1` is a defined trap,
    // reached only if `enter` returns.
    core::arch::naked_asm!(
        "ldr x2, [x0, #16]",
        "ldr x1, [x0, #8]",
        "ldr x0, [x0]",
        "blr {enter}",
        "brk #1",
        enter = sym crate::stack::switch::axle_task_enter,
    );
}

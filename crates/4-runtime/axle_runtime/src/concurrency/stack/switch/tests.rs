//! What a switch is worth is what a context gets back when it resumes, and the
//! only instrument for that is the registers themselves.
//!
//! [`test_switch_round_trip_returns_the_callee_saved_set`] hands the switch a
//! register file full of one recognisable word, drives a second context that
//! overwrites the same registers, and switches back. Every register that does
//! not read the first word again is a bit of the result, so a missing `pop`, a
//! missing `movups` pair or a wrong frame offset is a number rather than a
//! silence.
//!
//! [`test_enter_runs_the_entry_on_the_target_stack`] covers the other half.
//! `enter` saves nothing, so there is no register file for it to restore — what
//! it promises is that the entry runs *on the stack it was given*, and that is
//! what the entry records.
//!
//! `test_switch_moves_the_tib_with_the_stack_pointer` covers the round trip's
//! blind spot on Windows: a switch can restore every register while leaving
//! the TEB describing the stack the thread just left. Gated (and so not
//! linked) because the words exist on no other target.
//!
//! The activation-context stack pointer, the fourth word the Windows arms move,
//! has its own tests: that the task sees its pointer and the thread gets its own
//! back, that a context no switch has saved into leaves the thread's pointer
//! alone, that a saved zero is restored exactly, that `enter` installs the
//! context's word before the entry runs, that two tasks interleaving an
//! activation each deactivate on their own stack, and that the offset names the
//! stack an activation pushes on.
//!
//! # Why the second context starts from a laid frame
//!
//! A test cannot abandon its own frame: it has to be running somewhere when the
//! assertion happens. `enter` never returns, so the first context change is a
//! `switch` — and a `switch` needs both sides live, which is why the second
//! context is started from a frame [`lay_resume`] lays rather than from a save
//! half. That is a test artefact, not a production requirement: a task started
//! with `enter` needs no frame written for it, because nothing has to be
//! restored to reach its first instruction.
//!
//! The frame comes from the production writer, `init_resume_context`, through
//! the production trampoline, so a save sequence the writer no longer matches
//! is a bit in the result.
//!
//! # Reach
//!
//! The `arm` module below is gated to the arm this build targets, so these
//! tests exercise exactly one ABI: the host's. The other three arms are
//! compiled on their own targets and their coverage is the same set, but
//! nothing on a host of a different architecture runs them. The Windows tests
//! are the exception in the other direction — every x86-64 or aarch64 Windows
//! host runs them, and no host of either unix architecture compiles them.

use alloc::alloc::{alloc, dealloc, Layout};
use core::sync::atomic::{AtomicBool, Ordering};

use crate::stack::switch::{
    axle_task_switch, init_resume_context, TaskContext, CONTEXT_WORDS, RESUME_ALIGNMENT,
};
#[cfg(target_family = "windows")]
use crate::stack::switch::{ActivationContextStack, ACTIVATION_STACK_UNSET};

/// The bytes of stack each synthetic context runs on. Deep enough for an entry
/// that overwrites registers and makes one call — all either test asks.
const STACK_BYTES: usize = 64 * 1024;

/// What the probe loads into every callee-saved register it can reach. Small
/// enough to be a single `mov` immediate on both architectures.
const PATTERN: usize = 0x0a5c;

/// What the second context leaves in those registers. A save or a restore that
/// went missing shows the resumed context this word instead of its own, so the
/// failure is a wrong value and not a coincidence: a register the switch never
/// touched would hold neither word.
const GARBAGE: usize = 0x0c3a;

/// A stack for a synthetic context: 16-byte aligned, owned for the test's
/// lifetime, freed when it ends.
struct TestStack {
    base: *mut u8,
}

impl TestStack {
    fn new() -> Self {
        // SAFETY: `layout` has a non-zero size, which is the one requirement
        // `alloc` puts on its argument.
        let base = unsafe { alloc(layout()) };
        assert!(!base.is_null(), "the test's stack allocation failed");
        Self { base }
    }

    /// One past the last byte — where a context's first frame starts.
    fn top(&self) -> usize {
        self.base as usize + STACK_BYTES
    }
}

impl Drop for TestStack {
    fn drop(&mut self) {
        // SAFETY: `self.base` is the block `new` allocated and no other, freed
        // with the layout it was allocated under.
        unsafe { dealloc(self.base, layout()) };
    }
}

fn layout() -> Layout {
    Layout::from_size_align(STACK_BYTES, RESUME_ALIGNMENT)
        .expect("a 64 KiB stack is a valid resume-aligned layout")
}

fn context(sp: usize) -> TaskContext {
    TaskContext {
        sp,
        ..TaskContext::empty()
    }
}

/// Publish `stack`'s extent on `ctx`: the three stack-extent words the Windows
/// arms write into the TEB. Every context switched *to* gets it; the POSIX arms ignore it.
fn publish_bounds(ctx: &mut TaskContext, stack: &TestStack) {
    ctx.stack_base = stack.top();
    ctx.stack_limit = stack.base as usize;
    ctx.stack_reservation = stack.base as usize;
}

/// One past the last byte of `TestStack` that a resume frame may use: the
/// argument words anchored 16-byte-aligned below the top, the context block
/// below them — the arithmetic a real stack lays its first frame with.
fn resume_base(stack: &TestStack) -> usize {
    let arg_bytes = 2 * core::mem::size_of::<usize>();
    let anchor = (stack.top() - arg_bytes) & !(RESUME_ALIGNMENT - 1);
    anchor - CONTEXT_WORDS * core::mem::size_of::<usize>()
}

/// Lay a task's first frame on `stack` and report the context `sp` that resumes
/// it. The entry is reached through the same trampoline a real task's entry is,
/// so what these tests exercise is the production frame and not a second one
/// written to agree with it.
///
/// # Safety
///
/// `stack` must outlive the context, `entry` must not return, and `arg` must
/// stay alive and valid for as long as the entry may run.
unsafe fn lay_resume(
    stack: &TestStack,
    entry: unsafe extern "C" fn(*mut u8),
    arg: *mut u8,
) -> usize {
    let base = resume_base(stack);
    // SAFETY: the two pointer types differ only in the `unsafe` qualifier,
    // which `as` will not drop. The obligation it steps over is the frame's:
    // the entry must not return and `arg` outlives it — the caller's contract —
    // and only the trampoline reads the slot.
    let entry: extern "C" fn(*mut u8) = unsafe { core::mem::transmute(entry) };
    // SAFETY: the caller owns `[base, top)` — `TestStack`'s whole allocation —
    // and `init_resume_context` writes the context block plus two words inside
    // it, at the alignment `resume_base` anchored.
    unsafe {
        init_resume_context(base as *mut usize, entry, arg);
    }
    base
}

/// What the second context needs to hand control back: where to save itself and
/// what to resume.
#[repr(C)]
struct ReturnArgs {
    save_into: *mut TaskContext,
    resume: *const TaskContext,
}

/// What the bridge context needs to enter the task under test: the three
/// arguments of `axle_task_enter`, in that order.
#[repr(C)]
struct EnterArgs {
    to: *const TaskContext,
    entry: usize,
    arg: *mut u8,
}

/// What the entered task needs once it is running.
#[repr(C)]
struct EnterProbe {
    task_ctx: *mut TaskContext,
    resume: *const TaskContext,
    low: usize,
    high: usize,
    on_stack: *const AtomicBool,
    /// The activation-context stack word the entry must find live, and whether
    /// it did.
    #[cfg(target_family = "windows")]
    activation: ExpectedActivationStack,
}

/// The activation-context stack word `enter` must install before the entry
/// runs, and the entry's verdict on it.
#[cfg(target_family = "windows")]
struct ExpectedActivationStack {
    word: usize,
    matched: AtomicBool,
}

/// The entry `enter` is pointed at. It records whether it is running on the
/// stack it was given, then leaves through `switch`: a task's first act on its
/// stack is to become a context the scheduler can come back to.
extern "C" fn enter_entry(arg: *mut u8) {
    // SAFETY: `enter` calls this with the pointer the bridge was handed, which
    // is the `EnterProbe` the test keeps alive across the whole exchange.
    let probe = unsafe { &*(arg as *const EnterProbe) };
    let sp = arm::current_sp();
    #[cfg(target_family = "windows")]
    probe.activation.matched.store(
        arm::live_activation_stack() == probe.activation.word,
        Ordering::SeqCst,
    );
    // SAFETY: `task_ctx` and `resume` are the two contexts the test set up, and
    // `task_ctx`'s `sp` is a stale stack top this save overwrites.
    unsafe {
        (*probe.on_stack).store(probe.low <= sp && sp < probe.high, Ordering::SeqCst);
        axle_task_switch(probe.task_ctx, probe.resume);
    }
}

/// Every callee-saved register this arm's ABI has, loaded with one word,
/// carried across a switch into a context that overwrites them, and read back.
/// Zero means none of them moved.
#[test]
fn test_switch_round_trip_returns_the_callee_saved_set() {
    let stack = TestStack::new();
    let mut from = context(0);
    let mut to = context(0);
    publish_bounds(&mut to, &stack);

    let args = ReturnArgs {
        save_into: &mut to,
        resume: &from,
    };
    // SAFETY: `args` and `stack` outlive the exchange below, and the entry it
    // points the frame at never returns to the trampoline that calls it.
    to.sp = unsafe {
        lay_resume(
            &stack,
            arm::clobber_entry,
            &args as *const ReturnArgs as *mut u8,
        )
    };

    // SAFETY: `from` and `to` are this frame's contexts, `to` carries the frame
    // `lay_resume` wrote into `stack`, and the exchange returns to this frame
    // through the `from` context the switch saves first.
    let missing = unsafe { arm::probe(&mut from as *mut TaskContext, &to as *const TaskContext) };
    assert_eq!(
        missing, 0,
        "the switch did not give these registers back to the context that left them \
         (bitmask {missing:#x})"
    );
}

/// `enter` saves nothing, so what it owes is a stack: the entry has to be
/// running on the one it was handed.
#[test]
fn test_enter_runs_the_entry_on_the_target_stack() {
    let task_stack = TestStack::new();
    let bridge_stack = TestStack::new();
    let mut main_ctx = context(0);
    let mut bridge_ctx = context(0);
    let mut task_ctx = context(task_stack.top());
    let on_stack = AtomicBool::new(false);
    publish_bounds(&mut task_ctx, &task_stack);
    publish_bounds(&mut bridge_ctx, &bridge_stack);
    #[cfg(target_family = "windows")]
    let mut task_activation = ActivationContextStack::empty();
    #[cfg(target_family = "windows")]
    let task_word = task_activation.attach();
    #[cfg(target_family = "windows")]
    {
        task_ctx.activation_stack = task_word;
    }
    #[cfg(target_family = "windows")]
    let thread_activation = arm::live_activation_stack();

    let probe = EnterProbe {
        task_ctx: &mut task_ctx,
        resume: &main_ctx,
        low: task_stack.base as usize,
        high: task_stack.top(),
        on_stack: &on_stack,
        #[cfg(target_family = "windows")]
        activation: ExpectedActivationStack {
            word: task_word,
            matched: AtomicBool::new(false),
        },
    };
    let enter = EnterArgs {
        to: &task_ctx,
        entry: enter_entry as extern "C" fn(*mut u8) as usize,
        arg: &probe as *const EnterProbe as *mut u8,
    };
    // The bridge is the context a `switch` reaches — the only way a test frame
    // stays alive to assert — and its whole body enters the task under test and
    // abandons the bridge's own stack.
    // SAFETY: `enter` and `probe` outlive the exchange below — the bridge's
    // entry reads `enter` and abandons its own stack rather than returning.
    bridge_ctx.sp = unsafe {
        lay_resume(
            &bridge_stack,
            arm::bridge_entry,
            &enter as *const EnterArgs as *mut u8,
        )
    };

    // SAFETY: `main_ctx` and `bridge_ctx` are this frame's, the bridge carries
    // the frame `lay_resume` wrote, and the task hands control back through the
    // `main_ctx` this switch saves.
    unsafe { axle_task_switch(&mut main_ctx, &bridge_ctx) };

    // The switch's save half recorded the word this thread was running under on
    // `main_ctx`, so the resume half wrote it back to the TEB: a carrier always
    // resumes under the pointer it left, the property `ACTIVATION_STACK_UNSET`
    // documents. `main_ctx` was created carrying none, which the save overwrote.
    #[cfg(target_family = "windows")]
    assert_eq!(
        main_ctx.activation_stack, thread_activation,
        "the save half did not record the word the thread was running under"
    );
    // Belt-and-braces, not the restore itself: the resume half already put the
    // word back, and this rewrites the value the TEB holds so the thread's word
    // does not depend on that half writing it.
    #[cfg(target_family = "windows")]
    // SAFETY: restores the word read before the exchange, before anything that
    // reaches the loader runs on this thread.
    unsafe {
        arm::set_live_activation_stack(thread_activation);
    }
    assert!(
        on_stack.load(Ordering::SeqCst),
        "the entry ran outside the stack `enter` was pointed at"
    );
    #[cfg(target_family = "windows")]
    assert!(
        probe.activation.matched.load(Ordering::SeqCst),
        "`enter` did not install the context's activation-context stack before the entry ran"
    );
}

/// The register file is not the whole of a context: on Windows the OS also
/// keeps the stack's extent per thread, and a switch that moves `sp` without
/// moving those bounds leaves the kernel describing a stack the thread is not
/// on — no guard page to grow, no overflow detection, an access violation on
/// the first deep call rather than at the switch. Nothing in the register
/// round trip can see that, so it gets its own assertions.
#[cfg(target_family = "windows")]
#[test]
fn test_switch_moves_the_tib_with_the_stack_pointer() {
    let stack = TestStack::new();
    let live_base = arm::live_stack_base();
    let live_limit = arm::live_stack_limit();
    let live_reservation = arm::live_stack_reservation();
    let mut from = context(0);
    let mut to = context(0);
    publish_bounds(&mut to, &stack);

    let args = ReturnArgs {
        save_into: &mut to,
        resume: &from,
    };
    // SAFETY: `args` and `stack` outlive the exchange below, and the entry it
    // points the frame at never returns to the trampoline that calls it.
    to.sp = unsafe {
        lay_resume(
            &stack,
            arm::clobber_entry,
            &args as *const ReturnArgs as *mut u8,
        )
    };

    // SAFETY: `from` and `to` are this frame's contexts, `to` carries the frame
    // `lay_resume` wrote into `stack`, and the exchange returns to this frame
    // through the `from` context the switch saves first.
    let missing = unsafe { arm::probe(&mut from as *mut TaskContext, &to as *const TaskContext) };
    assert_eq!(
        missing, 0,
        "the switch did not give these registers back to the context that left them \
         (bitmask {missing:#x})"
    );

    // `from` starts zeroed, so a save half that skipped the outgoing bounds
    // leaves it reading zero rather than this thread's real ones.
    assert_eq!(
        (from.stack_base, from.stack_limit, from.stack_reservation),
        (live_base, live_limit, live_reservation),
        "the switch did not store the bounds this thread was running under"
    );
    // And `to` was published the test stack's extent, which the switch back out
    // of it must have saved the same way.
    assert_eq!(
        (to.stack_base, to.stack_limit, to.stack_reservation),
        (stack.top(), stack.base as usize, stack.base as usize),
        "the switch did not publish the target's bounds, or did not save them back"
    );
    assert_eq!(
        (
            arm::live_stack_base(),
            arm::live_stack_limit(),
            arm::live_stack_reservation()
        ),
        (live_base, live_limit, live_reservation),
        "the thread came back to a stack its own bounds do not describe"
    );
}

/// What the entry of [`probe_activation_switch`] needs: where to park itself,
/// where to resume, and the word it observed.
#[cfg(target_family = "windows")]
struct ActivationProbeArgs {
    park_into: *mut TaskContext,
    resume: *const TaskContext,
    seen: usize,
}

/// Record the activation-context stack pointer the thread runs under on the
/// task's stack, then switch back and never return.
///
/// # Safety
///
/// `arg` must point at a live [`ActivationProbeArgs`] whose two contexts are
/// live and writable by this thread.
#[cfg(target_family = "windows")]
unsafe extern "C" fn read_activation_stack_entry(arg: *mut u8) {
    let args = arg.cast::<ActivationProbeArgs>();
    // SAFETY: the caller guarantees `args` and both contexts it names are live;
    // the entry is only ever reached by the switch the test performs.
    unsafe {
        (*args).seen = arm::live_activation_stack();
        axle_task_switch((*args).park_into, (*args).resume);
    }
}

/// What one [`probe_activation_switch`] observed.
#[cfg(target_family = "windows")]
struct ActivationOutcome {
    /// The thread's word when the probe started, before any override.
    thread_before: usize,
    /// The word the task read while it ran.
    seen: usize,
    /// The word the switch stored on the context it left.
    saved_from: usize,
    /// The word the switch back out of the task stored on the task's context.
    saved_to: usize,
    /// The thread's word right after the switch back.
    live_after: usize,
}

/// Switch from a fresh context into a task carrying `task_word`, let it read the
/// live word and switch back.
///
/// With `thread_word`, the thread's own word is replaced by it just before the
/// switch, so the outgoing word is a value the test chose. The thread's original
/// word is put back before this returns, whatever the switch left behind.
#[cfg(target_family = "windows")]
fn probe_activation_switch(task_word: usize, thread_word: Option<usize>) -> ActivationOutcome {
    let stack = TestStack::new();
    let thread_before = arm::live_activation_stack();
    let mut from = context(0);
    let mut to = context(0);
    publish_bounds(&mut to, &stack);
    to.activation_stack = task_word;
    let from_ptr: *mut TaskContext = &mut from;
    let to_ptr: *mut TaskContext = &mut to;
    let mut args = ActivationProbeArgs {
        park_into: to_ptr,
        resume: from_ptr,
        seen: 0,
    };
    // SAFETY: `args` and `stack` outlive the exchange below, and the entry the
    // frame points at never returns to the trampoline that calls it.
    let sp = unsafe {
        lay_resume(
            &stack,
            read_activation_stack_entry,
            core::ptr::addr_of_mut!(args).cast::<u8>(),
        )
    };
    // SAFETY: `to_ptr` names this frame's own live context.
    unsafe { (*to_ptr).sp = sp };

    if let Some(word) = thread_word {
        // SAFETY: restored below, before anything but the switch pair and plain
        // loads runs on this thread.
        unsafe { arm::set_live_activation_stack(word) };
    }
    // SAFETY: both contexts are this frame's, `to` carries the frame
    // `lay_resume` wrote, and the entry switches back through `from`.
    unsafe { axle_task_switch(from_ptr, to_ptr) };
    let live_after = arm::live_activation_stack();
    // SAFETY: puts back the word read at the start of this function.
    unsafe { arm::set_live_activation_stack(thread_before) };

    // SAFETY: the task is parked, so nothing else touches these words; the
    // reads are volatile because the writes happened inside the switch.
    let (seen, saved_from, saved_to) = unsafe {
        (
            core::ptr::read_volatile(core::ptr::addr_of!(args.seen)),
            core::ptr::read_volatile(core::ptr::addr_of!((*from_ptr).activation_stack)),
            core::ptr::read_volatile(core::ptr::addr_of!((*to_ptr).activation_stack)),
        )
    };
    ActivationOutcome {
        thread_before,
        seen,
        saved_from,
        saved_to,
        live_after,
    }
}

/// The activation-context stack is the thread-shared word that foreign code
/// pushes frames on: a switch that left it alone lets one task pop another's
/// frame. The task must see its own pointer, the thread must get its own back,
/// and each context must hold the pointer it left under.
#[cfg(target_family = "windows")]
#[test]
fn test_switch_moves_the_activation_stack_word_with_the_stack_pointer() {
    let mut task_activation = ActivationContextStack::empty();
    let task_word = task_activation.attach();
    let outcome = probe_activation_switch(task_word, None);
    assert_ne!(outcome.thread_before, 0, "a live thread has a word");
    assert_ne!(
        task_word, outcome.thread_before,
        "the probe needs two distinct pointers"
    );
    assert_eq!(
        outcome.seen, task_word,
        "the task ran under the thread's activation stack, not its own"
    );
    assert_eq!(
        outcome.saved_from, outcome.thread_before,
        "the switch did not store the pointer the thread was running under"
    );
    assert_eq!(
        outcome.saved_to, task_word,
        "the switch back out of the task lost the pointer it ran under"
    );
    assert_eq!(
        outcome.live_after, outcome.thread_before,
        "the thread came back under another context's activation stack"
    );
}

/// A context no switch has saved into carries no activation stack and must
/// leave the thread's pointer where it is.
#[cfg(target_family = "windows")]
#[test]
fn test_switch_keeps_the_thread_activation_stack_for_a_context_without_one() {
    let before = arm::live_activation_stack();
    assert_ne!(before, 0, "a live thread has a word");
    let outcome = probe_activation_switch(ACTIVATION_STACK_UNSET, None);
    assert_eq!(
        outcome.seen, before,
        "a context without an activation stack replaced the thread's pointer"
    );
    assert_eq!(outcome.live_after, before);
    assert_eq!(
        outcome.saved_from, before,
        "the outgoing context did not store the thread's pointer"
    );
    assert_eq!(
        outcome.saved_to, before,
        "the unset context left under another pointer than the thread's"
    );
}

/// A saved word is written back exactly, zero included: the carrier that left
/// under a zero word must resume under it, not under the task's pointer. Runs
/// on a thread of its own, whose word the probe overwrites and restores.
#[cfg(target_family = "windows")]
#[test]
fn test_switch_restores_a_saved_zero_activation_stack_word_exactly() {
    let (task_word, outcome) = std::thread::spawn(|| {
        let mut task_activation = ActivationContextStack::empty();
        let task_word = task_activation.attach();
        let outcome = probe_activation_switch(task_word, Some(0));
        (task_word, outcome)
    })
    .join()
    .expect("the probe thread ran to completion");
    assert_eq!(
        outcome.seen, task_word,
        "the task ran under its own pointer"
    );
    assert_eq!(outcome.saved_from, 0, "the outgoing zero was not stored");
    assert_eq!(
        outcome.live_after, 0,
        "the thread did not get its saved zero back and kept the task's pointer"
    );
}

/// What the activation functions of `kernel32` need, declared here because the
/// offset test is the one place that drives them.
#[cfg(target_family = "windows")]
#[allow(non_snake_case, reason = "the kernel32 import names")]
mod activation_api {
    use core::ffi::c_void;

    /// `ACTCTXW`.
    #[repr(C)]
    pub(super) struct ActivationContextRequest {
        pub(super) size: u32,
        pub(super) flags: u32,
        pub(super) source: *const u16,
        pub(super) processor_architecture: u16,
        pub(super) language_id: u16,
        pub(super) assembly_directory: *const u16,
        pub(super) resource_name: *const u16,
        pub(super) application_name: *const u16,
        pub(super) module: *mut c_void,
    }

    #[link(name = "kernel32")]
    unsafe extern "system" {
        pub(super) fn CreateActCtxW(request: *const ActivationContextRequest) -> *mut c_void;
        pub(super) fn ActivateActCtx(handle: *mut c_void, cookie: *mut usize) -> i32;
        pub(super) fn DeactivateActCtx(flags: u32, cookie: usize) -> i32;
        pub(super) fn ReleaseActCtx(handle: *mut c_void);
    }

    /// What `CreateActCtxW` returns on failure.
    const INVALID_HANDLE_VALUE: isize = -1;

    const MANIFEST: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<assembly xmlns="urn:schemas-microsoft-com:asm.v1" manifestVersion="1.0">
  <assemblyIdentity version="1.0.0.0" processorArchitecture="*" name="axle.runtime.probe" type="win32"/>
</assembly>
"#;

    /// Distinguishes the manifest files of tests running in parallel.
    static MANIFEST_SEQUENCE: core::sync::atomic::AtomicUsize =
        core::sync::atomic::AtomicUsize::new(0);

    /// A fresh activation context built from an empty manifest, for the caller
    /// to release with `ReleaseActCtx`.
    pub(super) fn create_probe_context() -> *mut c_void {
        use std::os::windows::ffi::OsStrExt;

        let sequence = MANIFEST_SEQUENCE.fetch_add(1, core::sync::atomic::Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "axle_runtime_activation_probe_{}_{sequence}.manifest",
            std::process::id()
        ));
        std::fs::write(&path, MANIFEST).expect("the temp directory takes the probe manifest");
        let source: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
        let request = ActivationContextRequest {
            size: core::mem::size_of::<ActivationContextRequest>() as u32,
            flags: 0,
            source: source.as_ptr(),
            processor_architecture: 0,
            language_id: 0,
            assembly_directory: core::ptr::null(),
            resource_name: core::ptr::null(),
            application_name: core::ptr::null(),
            module: core::ptr::null_mut(),
        };
        // SAFETY: `request` is a fully initialised `ACTCTXW` whose `source` is a
        // NUL-terminated wide path that outlives the call.
        let handle = unsafe { CreateActCtxW(&request) };
        std::fs::remove_file(&path).expect("the probe manifest was written above");
        assert_ne!(
            handle as isize, INVALID_HANDLE_VALUE,
            "the loader refused the probe manifest"
        );
        handle
    }
}

/// How a task of the interleave probe ends its activation.
#[cfg(target_family = "windows")]
#[derive(Clone, Copy)]
enum Deactivation {
    /// Before it first switches out.
    BeforeSwitchingOut,
    /// After it is resumed.
    AfterResume,
}

/// What one task of the interleave probe needs, and what it observed.
#[cfg(target_family = "windows")]
struct InterleaveArgs {
    handle: *mut core::ffi::c_void,
    park_into: *mut TaskContext,
    resume: *const TaskContext,
    deactivation: Deactivation,
    cookie: usize,
    activated: i32,
    deactivated: i32,
}

/// Activate the context on the stack the task runs under, deactivate it where
/// `deactivation` says, and switch back.
///
/// # Safety
///
/// `arg` must point at a live [`InterleaveArgs`] whose two contexts are live
/// and writable by this thread.
#[cfg(target_family = "windows")]
unsafe extern "C" fn interleave_entry(arg: *mut u8) {
    let args = arg.cast::<InterleaveArgs>();
    // SAFETY: the caller guarantees `args` and both contexts it names are live;
    // the entry is only reached by the switches the test performs.
    unsafe {
        (*args).activated =
            activation_api::ActivateActCtx((*args).handle, core::ptr::addr_of_mut!((*args).cookie));
        if let Deactivation::BeforeSwitchingOut = (*args).deactivation {
            (*args).deactivated = activation_api::DeactivateActCtx(0, (*args).cookie);
        }
        axle_task_switch((*args).park_into, (*args).resume);
        (*args).deactivated = activation_api::DeactivateActCtx(0, (*args).cookie);
        axle_task_switch((*args).park_into, (*args).resume);
    }
}

/// Task A activates and suspends; task B activates and deactivates; A resumes
/// and deactivates. Each task owns an activation stack, so both deactivations
/// succeed and both stacks end with no active frame; tasks sharing the thread's
/// stack would pop each other's frame.
#[cfg(target_family = "windows")]
#[test]
fn test_switch_interleaved_activations_each_deactivate_on_their_own_stack() {
    let handle = activation_api::create_probe_context();
    let stack_a = TestStack::new();
    let stack_b = TestStack::new();
    let mut activation_a = ActivationContextStack::empty();
    let mut activation_b = ActivationContextStack::empty();
    let word_a = activation_a.attach();
    let word_b = activation_b.attach();
    let mut main = context(0);
    let mut task_a = context(0);
    let mut task_b = context(0);
    publish_bounds(&mut task_a, &stack_a);
    publish_bounds(&mut task_b, &stack_b);
    task_a.activation_stack = word_a;
    task_b.activation_stack = word_b;
    let main_ptr: *mut TaskContext = &mut main;
    let a_ptr: *mut TaskContext = &mut task_a;
    let b_ptr: *mut TaskContext = &mut task_b;
    let mut args_a = InterleaveArgs {
        handle,
        park_into: a_ptr,
        resume: main_ptr,
        deactivation: Deactivation::AfterResume,
        cookie: 0,
        activated: 0,
        deactivated: 0,
    };
    let mut args_b = InterleaveArgs {
        handle,
        park_into: b_ptr,
        resume: main_ptr,
        deactivation: Deactivation::BeforeSwitchingOut,
        cookie: 0,
        activated: 0,
        deactivated: 0,
    };
    // SAFETY: both argument blocks and both stacks outlive the exchanges below,
    // and the entry never returns to the trampoline that calls it.
    unsafe {
        (*a_ptr).sp = lay_resume(
            &stack_a,
            interleave_entry,
            core::ptr::addr_of_mut!(args_a).cast::<u8>(),
        );
        (*b_ptr).sp = lay_resume(
            &stack_b,
            interleave_entry,
            core::ptr::addr_of_mut!(args_b).cast::<u8>(),
        );
    }
    // SAFETY: the three contexts are this frame's; each task switches back
    // through `main`, which every switch out of it saves first.
    unsafe {
        axle_task_switch(main_ptr, a_ptr);
        axle_task_switch(main_ptr, b_ptr);
        axle_task_switch(main_ptr, a_ptr);
    }

    // SAFETY: each word names a stack that outlives the test; the first member
    // is the pointer-sized `ActiveFrame`.
    let (frame_a, frame_b) = unsafe {
        (
            core::ptr::read_volatile(word_a as *const usize),
            core::ptr::read_volatile(word_b as *const usize),
        )
    };
    // SAFETY: `handle` was created above and no task has it active any more.
    unsafe { activation_api::ReleaseActCtx(handle) };

    assert_ne!(args_a.activated, 0, "task A's activation failed");
    assert_ne!(args_b.activated, 0, "task B's activation failed");
    assert_ne!(
        args_b.deactivated, 0,
        "task B could not deactivate while A was suspended mid-activation"
    );
    assert_ne!(
        args_a.deactivated, 0,
        "task A could not deactivate after B ran: its frame was popped or lost"
    );
    assert_eq!(frame_a, 0, "task A's stack kept a frame");
    assert_eq!(frame_b, 0, "task B's stack kept a frame");
}

/// The offset the switch writes is the OS's, not a neighbouring field's: an
/// activation pushes a frame on the stack the word names, so the structure the
/// word points at must see its `ActiveFrame` change across an activation and
/// come back after the deactivation, and the word itself must not move. A wrong
/// offset reads some other pointer-shaped field, whose target does neither.
#[cfg(target_family = "windows")]
#[test]
fn test_teb_activation_stack_word_names_the_stack_an_activation_pushes_on() {
    use activation_api::{ActivateActCtx, DeactivateActCtx, ReleaseActCtx};

    let handle = activation_api::create_probe_context();

    let word = arm::live_activation_stack();
    assert_ne!(
        word, 0,
        "the thread has no activation-context stack pointer"
    );
    // SAFETY: a live thread's word points at its `ACTIVATION_CONTEXT_STACK`,
    // whose first member `ActiveFrame` is a readable pointer-sized word.
    let active_frame = || unsafe { core::ptr::read_volatile(word as *const usize) };
    let frame_before = active_frame();
    let mut cookie = 0usize;
    // SAFETY: `handle` is the context created above and `cookie` is writable.
    let activated = unsafe { ActivateActCtx(handle, &mut cookie) };
    let frame_during = active_frame();
    let word_during = arm::live_activation_stack();
    // SAFETY: undoes the activation above with the cookie it returned.
    let deactivated = unsafe { DeactivateActCtx(0, cookie) };
    let frame_after = active_frame();
    // SAFETY: `handle` was created above and is no longer active.
    unsafe { ReleaseActCtx(handle) };

    assert_ne!(activated, 0, "the activation failed");
    assert_ne!(deactivated, 0, "the deactivation failed");
    assert_eq!(word_during, word, "the word moved during an activation");
    assert_ne!(
        frame_during, frame_before,
        "an activation did not change the `ActiveFrame` the word points at: \
         the offset names another field"
    );
    assert_eq!(frame_after, frame_before, "the deactivation left a frame");
}

#[cfg(all(target_arch = "x86_64", target_family = "unix"))]
mod arm {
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
}

#[cfg(all(target_arch = "x86_64", target_family = "windows"))]
mod arm {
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
}

#[cfg(all(target_arch = "aarch64", target_family = "unix"))]
mod arm {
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
}

#[cfg(all(target_arch = "aarch64", target_family = "windows"))]
mod arm {
    use crate::stack::switch::tests::{GARBAGE, PATTERN};
    use crate::stack::switch::{
        TaskContext, TEB_ACTIVATION_CONTEXT_STACK_OFFSET, TEB_DEALLOCATION_STACK_OFFSET,
        TEB_STACK_BASE_OFFSET, TEB_STACK_LIMIT_OFFSET,
    };

    /// The FP control bit this arm's probe installs to prove `fpcr` is saved.
    const FPCR_PROBE: usize = 0x0100_0000;
    const FPSR_PROBE: usize = 1;

    /// The activation-context stack pointer the OS currently holds for this
    /// thread — `TEB.ActivationContextStackPointer`.
    pub(super) fn live_activation_stack() -> usize {
        let word: usize;
        // SAFETY: reads a word of the TEB `x18` holds, at the offset the
        // structure defines for `ActivationContextStackPointer`.
        unsafe {
            core::arch::asm!(
                "ldr {}, [x18, #{offset}]",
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
                "str {}, [x18, #{offset}]",
                in(reg) word,
                offset = const TEB_ACTIVATION_CONTEXT_STACK_OFFSET,
                options(nostack, preserves_flags)
            );
        }
    }

    pub(super) fn current_sp() -> usize {
        let sp: usize;
        // SAFETY: reads `sp`; touches no memory and leaves no flags.
        unsafe { core::arch::asm!("mov {}, sp", out(reg) sp, options(nostack, nomem)) };
        sp
    }

    /// The high address the OS currently holds for this thread's stack.
    pub(super) fn live_stack_base() -> usize {
        let base: usize;
        // SAFETY: reads `NtTib.StackBase` of the current thread. `x18` is the
        // TEB on this platform and the offset is the structure's own.
        unsafe {
            core::arch::asm!(
                "ldr {}, [x18, #{offset}]",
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
                "ldr {}, [x18, #{offset}]",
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
        // SAFETY: reads a word of the TEB `x18` holds, at the offset the
        // structure defines for `DeallocationStack`.
        unsafe {
            core::arch::asm!(
                "ldr {}, [x18, #{offset}]",
                out(reg) reservation,
                offset = const TEB_DEALLOCATION_STACK_OFFSET,
                options(nostack, preserves_flags)
            );
        }
        reservation
    }

    /// `from` and `to` arrive in `x0` and `x1`.
    ///
    /// # Safety
    ///
    /// `from` must be a live `TaskContext` this thread may write and `to` a
    /// context whose `sp` a call to `lay_resume` produced.
    #[unsafe(naked)]
    pub(super) unsafe extern "C" fn probe(_from: *mut TaskContext, _to: *const TaskContext) -> u64 {
        // SAFETY: identical to the AAPCS64 arm's probe, whose bit assignment it
        // shares. `x9`-`x11` are scratch; `x0` and `x1` still hold the switch's
        // arguments at the `bl`, and `x18` is the platform register, untouched
        // here and not part of any context.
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
        // SAFETY: as on the AAPCS64 arm — `x0` is the entry argument the resume
        // trampoline loaded, holding a `ReturnArgs` the caller keeps alive, read
        // back to front so `x0` still holds the base when the last load runs;
        // `sp` stays 16-aligned, and `brk #1` is a defined trap. `x18` is the
        // platform register and is deliberately not part of any context.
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
}

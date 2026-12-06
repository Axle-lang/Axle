//! The unix half of [`super`]'s platform seam: a `SIGSEGV` / `SIGBUS` action
//! installed once for the process, and a guarded alternate stack per thread for
//! it to run on.
//!
//! Whatever held the two signals before (the standard library's overflow
//! reporter, a sanitizer, a host crash handler) is recorded first and handed
//! every fault the resolver declines, so linking this runtime takes nothing away
//! from them.

use core::cell::{Cell, UnsafeCell};
use core::ffi::c_void;
use core::mem::{self, MaybeUninit};
use core::ptr;
use core::sync::atomic::{AtomicBool, AtomicPtr, AtomicU8, Ordering};

use super::{FaultDisposition, FaultReport, FaultResolver};

/// Bytes of alternate stack the handler runs on, above its guard page.
///
/// A design bound: enough for the resolver plus a formatted one-line
/// diagnostic, both of which are deliberately allocation-free and shallow.
const ALT_STACK_BYTES: usize = 64 * 1024;

/// The registered resolver, or null before [`set_fault_resolver`].
static RESOLVER: AtomicPtr<()> = AtomicPtr::new(ptr::null_mut());

/// Whether the process-wide action is installed: [`INSTALL_NONE`] until the
/// first carrier arms, then [`INSTALL_DONE`] — or [`INSTALL_REFUSED`] when the
/// platform said no, which is a property of the platform and is not asked
/// again.
static INSTALLED: AtomicU8 = AtomicU8::new(INSTALL_NONE);
const INSTALL_NONE: u8 = 0;
const INSTALL_BUSY: u8 = 1;
const INSTALL_DONE: u8 = 2;
const INSTALL_REFUSED: u8 = 3;

thread_local! {
    /// The alternate stack this thread installed — its mapping base, guard page
    /// included — or null when it installed none. Kept so the thread's teardown
    /// can unmap it; a thread that found an alternate stack already installed
    /// records nothing and leaves that one to its owner.
    static ALT_STACK: Cell<*mut c_void> = const { Cell::new(ptr::null_mut()) };
}

/// The action one of the two signals had before this module installed its own,
/// written once under the install lock and read by the handler only after
/// `saved` is published.
struct PreviousAction {
    saved: AtomicBool,
    action: UnsafeCell<MaybeUninit<libc::sigaction>>,
}

// SAFETY: `action` is written by the one thread holding `INSTALL_BUSY`, before
// `saved` is stored with release ordering, and never again; every reader loads
// `saved` with acquire ordering first. No write can therefore race a read.
unsafe impl Sync for PreviousAction {}

impl PreviousAction {
    const fn new() -> PreviousAction {
        PreviousAction {
            saved: AtomicBool::new(false),
            action: UnsafeCell::new(MaybeUninit::uninit()),
        }
    }

    /// Record the action `signal` has now. `false` when the query fails, in
    /// which case nothing is recorded and a declined fault goes to the default.
    ///
    /// Queried before the install rather than returned by it, so the record is
    /// complete before this module's handler can run on any thread.
    fn record(&self, signal: i32) -> bool {
        let slot = self.action.get().cast::<libc::sigaction>();
        // SAFETY: only the thread holding `INSTALL_BUSY` reaches this, once, and
        // no reader looks at `action` before `saved` is published below. A null
        // new action makes `sigaction` a query that writes the old one.
        let queried = unsafe { libc::sigaction(signal, ptr::null(), slot) == 0 };
        if queried {
            self.saved.store(true, Ordering::Release);
        }
        queried
    }

    /// The recorded action, once it has been recorded.
    fn get(&self) -> Option<&libc::sigaction> {
        if !self.saved.load(Ordering::Acquire) {
            return None;
        }
        // SAFETY: `saved` is set only after `sigaction` filled the slot, and the
        // slot is never written again.
        Some(unsafe { (*self.action.get()).assume_init_ref() })
    }
}

/// What `SIGSEGV` had before this module's action.
static PREVIOUS_SEGV: PreviousAction = PreviousAction::new();
/// What `SIGBUS` had before this module's action.
static PREVIOUS_BUS: PreviousAction = PreviousAction::new();

extern "C" fn on_fault(signal: i32, info: *mut libc::siginfo_t, context: *mut c_void) {
    let stored = RESOLVER.load(Ordering::Acquire);
    if stored.is_null() {
        decline(signal, info, context);
        return;
    }
    // SAFETY: `set_fault_resolver` publishes a `FaultResolver` with release
    // ordering before it installs this action, and nothing clears the slot.
    let resolver: FaultResolver = unsafe { mem::transmute(stored) };
    match resolver(FaultReport::Address(fault_addr(info))) {
        FaultDisposition::Resume => {}
        FaultDisposition::Unhandled => decline(signal, info, context),
    }
}

/// Hand a fault the resolver will not fix to whatever held the signal before.
fn decline(signal: i32, info: *mut libc::siginfo_t, context: *mut c_void) {
    let previous = match signal {
        libc::SIGSEGV => PREVIOUS_SEGV.get(),
        libc::SIGBUS => PREVIOUS_BUS.get(),
        _ => None,
    };
    match previous {
        // SAFETY: the kernel delivered `signal` with `info` and `context` to this
        // handler, which is exactly what the previous one expects to receive.
        Some(action) => unsafe { chain_to(action, signal, info, context) },
        None => return_to_the_default(signal),
    }
}

/// How a recorded action takes a fault it is handed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Chain {
    /// `SIG_DFL` or `SIG_IGN`: no code to call. The action is put back and the
    /// handler returns, so the faulting instruction faults again under it.
    Reinstall,
    /// A three-argument `SA_SIGINFO` handler.
    WithInfo,
    /// A one-argument handler.
    Plain,
}

impl Chain {
    fn of(action: &libc::sigaction) -> Chain {
        if action.sa_sigaction == libc::SIG_DFL || action.sa_sigaction == libc::SIG_IGN {
            Chain::Reinstall
        } else if action.sa_flags & libc::SA_SIGINFO != 0 {
            Chain::WithInfo
        } else {
            Chain::Plain
        }
    }
}

/// Run `action` for this fault, the way the kernel would have had it been the
/// installed one.
///
/// A handler is called directly, on this alternate stack, under the delivery
/// conditions its flags ask for ([`enter_delivery`]); this action stays
/// installed unless the recorded one was one-shot, so a later fault still
/// reaches the resolver first. `SIG_DFL` and `SIG_IGN` carry no code, so they
/// are reinstalled and the instruction re-executed under them — the kernel
/// delivers the default for a synchronous fault either way.
///
/// # Safety
///
/// `info` and `context` must be what the kernel delivered `signal` with, and
/// `action` an action recorded for `signal`.
unsafe fn chain_to(
    action: &libc::sigaction,
    signal: i32,
    info: *mut libc::siginfo_t,
    context: *mut c_void,
) {
    match Chain::of(action) {
        Chain::Reinstall => {
            // SAFETY: re-installing an action the kernel itself reported for
            // this signal; `sigaction` is async-signal-safe.
            if unsafe { libc::sigaction(signal, action, ptr::null_mut()) } != 0 {
                return_to_the_default(signal);
            }
        }
        Chain::WithInfo => {
            // SAFETY: `SA_SIGINFO` says the address is a three-argument handler,
            // and the arguments are the kernel's own for this delivery.
            let handler: extern "C" fn(i32, *mut libc::siginfo_t, *mut c_void) =
                unsafe { mem::transmute(action.sa_sigaction) };
            let saved = enter_delivery(action, signal);
            handler(signal, info, context);
            saved.restore();
        }
        Chain::Plain => {
            // SAFETY: without `SA_SIGINFO` the address is a one-argument handler.
            let handler: extern "C" fn(i32) = unsafe { mem::transmute(action.sa_sigaction) };
            let saved = enter_delivery(action, signal);
            handler(signal);
            saved.restore();
        }
    }
}

/// The signal mask this thread had before [`enter_delivery`] widened it, or
/// nothing when the mask could not be read and was therefore left alone.
struct SavedMask(Option<libc::sigset_t>);

impl SavedMask {
    /// Put the mask back as the chained handler found it.
    fn restore(self) {
        if let Some(previous) = self.0 {
            // SAFETY: `previous` is the set `pthread_sigmask` itself reported
            // for this thread; the call is async-signal-safe.
            unsafe { libc::pthread_sigmask(libc::SIG_SETMASK, &previous, ptr::null_mut()) };
        }
    }
}

/// Set up what the kernel would have set up before calling `action`'s handler.
///
/// `SA_RESETHAND` makes the action one-shot: the kernel resets the disposition
/// to the default *before* the handler runs, so a handler that returns lets the
/// re-executed instruction fault under the default. Calling it with this
/// module's action still installed would hand that refault back here, and on to
/// the same handler, forever. The action's `sa_mask` joins the blocked set, and
/// `SA_NODEFER` leaves the signal itself unblocked unless that mask names it —
/// a handler written to take a nested fault gets the delivery it expects.
fn enter_delivery(action: &libc::sigaction, signal: i32) -> SavedMask {
    if action.sa_flags & libc::SA_RESETHAND != 0 {
        return_to_the_default(signal);
    }
    // SAFETY: an all-zero `sigset_t` is a valid out-parameter.
    let mut previous: libc::sigset_t = unsafe { mem::zeroed() };
    // SAFETY: `sa_mask` is the set the kernel reported with the action, and
    // `previous` is a live local the call writes.
    if unsafe { libc::pthread_sigmask(libc::SIG_BLOCK, &action.sa_mask, &mut previous) } != 0 {
        return SavedMask(None);
    }
    // SAFETY: `sa_mask` is an initialised set.
    let masked_by_action = unsafe { libc::sigismember(&action.sa_mask, signal) } == 1;
    if action.sa_flags & libc::SA_NODEFER != 0 && !masked_by_action {
        // SAFETY: an all-zero `sigset_t` is a valid out-parameter.
        let mut only: libc::sigset_t = unsafe { mem::zeroed() };
        // SAFETY: `only` is a live local; both calls write inside it, and the
        // mask change is undone by `SavedMask::restore`.
        unsafe {
            libc::sigemptyset(&mut only);
            libc::sigaddset(&mut only, signal);
            libc::pthread_sigmask(libc::SIG_UNBLOCK, &only, ptr::null_mut());
        }
    }
    SavedMask(Some(previous))
}

/// Restore the default action and return, so the faulting instruction runs
/// again and faults under it.
///
/// Returning is the one way to hand a synchronous fault to the default action:
/// the signal is blocked inside its own handler, so a `raise` here would only
/// leave it pending, and whatever ran next would decide the exit status. The
/// re-executed instruction faults afresh with the default action in place,
/// which reports the signal that was delivered — a core, a debugger stop, the
/// shell's `SIGSEGV` — rather than an abort that names nothing.
fn return_to_the_default(signal: i32) {
    // SAFETY: resetting the disposition of the signal being handled; nothing
    // here observes memory the fault may have interrupted.
    unsafe { libc::signal(signal, libc::SIG_DFL) };
}

/// The address the fault touched.
// On these targets `si_addr` is an accessor over the struct's union.
#[cfg(any(target_os = "linux", target_os = "android"))]
fn fault_addr(info: *const libc::siginfo_t) -> usize {
    // SAFETY: the kernel filled `info` for this `SA_SIGINFO` handler.
    unsafe { (*info).si_addr() as usize }
}

/// The address the fault touched.
// Elsewhere it is a plain field of the struct.
#[cfg(not(any(target_os = "linux", target_os = "android")))]
fn fault_addr(info: *const libc::siginfo_t) -> usize {
    // SAFETY: as in the Linux arm.
    unsafe { (*info).si_addr as usize }
}

/// Install the action once for the process. Every later call answers what the
/// first one got: a second `sigaction` would change nothing but could race a
/// thread already inside the handler.
pub(super) fn set_fault_resolver(resolver: FaultResolver) -> bool {
    loop {
        match INSTALLED.compare_exchange(
            INSTALL_NONE,
            INSTALL_BUSY,
            Ordering::AcqRel,
            Ordering::Acquire,
        ) {
            Ok(_) => break,
            Err(INSTALL_DONE) => return true,
            Err(INSTALL_REFUSED) => return false,
            Err(_) => core::hint::spin_loop(),
        }
    }
    // Published only by the call that wins the gate, so a later call with another
    // resolver cannot replace the one the installed handler already reads.
    RESOLVER.store(resolver as *mut (), Ordering::Release);
    // SAFETY: `sigaction` is a C struct of integers and function pointers, so
    // an all-zero value is a valid one — the empty action — and the handler
    // field is overwritten before the struct is used.
    let mut action: libc::sigaction = unsafe { mem::zeroed() };
    action.sa_sigaction = on_fault as *const () as usize;
    action.sa_flags = libc::SA_SIGINFO | libc::SA_ONSTACK;
    // SAFETY: `sigemptyset` only writes the field it is handed.
    unsafe { libc::sigemptyset(&mut action.sa_mask) };
    // The previous actions are recorded first, so a fault this handler declines
    // already has somewhere to go the moment the handler is live.
    let recorded = PREVIOUS_SEGV.record(libc::SIGSEGV) && PREVIOUS_BUS.record(libc::SIGBUS);
    // SAFETY: installing the action for the two faulting signals.
    let installed = recorded
        && unsafe {
            libc::sigaction(libc::SIGSEGV, &action, ptr::null_mut()) == 0
                && libc::sigaction(libc::SIGBUS, &action, ptr::null_mut()) == 0
        };
    INSTALLED.store(
        if installed {
            INSTALL_DONE
        } else {
            INSTALL_REFUSED
        },
        Ordering::Release,
    );
    installed
}

/// Give this thread a guarded alternate stack, unless it already has one.
///
/// An alternate stack some other code installed is kept: replacing it would
/// strand whatever that code runs on it, and any alternate stack at all is
/// what keeps the handler off the stack that just overflowed.
pub(super) fn arm_fault_stack() -> bool {
    // SAFETY: an all-zero `stack_t` is a valid out-parameter.
    let mut current: libc::stack_t = unsafe { mem::zeroed() };
    // SAFETY: a query only — a null new stack changes nothing.
    if unsafe { libc::sigaltstack(ptr::null(), &mut current) } != 0 {
        return false;
    }
    if current.ss_flags & libc::SS_DISABLE == 0 {
        return true;
    }
    let page = crate::stack::block::page_size();
    let bytes = ALT_STACK_BYTES + page;
    // SAFETY: a fresh private anonymous mapping, used only as this thread's
    // signal stack.
    let base = unsafe {
        libc::mmap(
            ptr::null_mut(),
            bytes,
            libc::PROT_READ | libc::PROT_WRITE,
            libc::MAP_PRIVATE | libc::MAP_ANONYMOUS,
            -1,
            0,
        )
    };
    if base == libc::MAP_FAILED {
        return false;
    }
    // The lowest page is the alternate stack's own guard: a handler that
    // overran it faults there instead of writing into whatever is mapped below.
    // SAFETY: `[base, base + page)` is the first page of the mapping above.
    let guarded = unsafe { libc::mprotect(base, page, libc::PROT_NONE) } == 0;
    let alt = libc::stack_t {
        // SAFETY: `page` bytes into a mapping of `bytes > page` bytes.
        ss_sp: unsafe { base.cast::<u8>().add(page) }.cast(),
        ss_flags: 0,
        ss_size: ALT_STACK_BYTES,
    };
    // SAFETY: `alt` describes a live mapping of exactly `ALT_STACK_BYTES`
    // above the guard, and the kernel records it for the calling thread.
    if !guarded || unsafe { libc::sigaltstack(&alt, ptr::null_mut()) } != 0 {
        // SAFETY: `base` / `bytes` is the pair `mmap` returned just above.
        unsafe { libc::munmap(base, bytes) };
        return false;
    }
    if ALT_STACK.try_with(|slot| slot.set(base)).is_err() {
        // No slot to remember the mapping in means `disarm_fault_stack` could
        // never find it: take the alternate stack back down rather than leak it.
        let off = libc::stack_t {
            ss_sp: ptr::null_mut(),
            ss_flags: libc::SS_DISABLE,
            ss_size: 0,
        };
        // SAFETY: disables the alternate stack this thread just installed, then
        // unmaps the `mmap` pair it lived in; nothing else refers to either.
        unsafe {
            libc::sigaltstack(&off, ptr::null_mut());
            libc::munmap(base, bytes);
        }
        return false;
    }
    true
}

/// Uninstall and unmap the alternate stack this thread installed, if any.
pub(super) fn disarm_fault_stack() {
    let base = ALT_STACK
        .try_with(|slot| slot.replace(ptr::null_mut()))
        .unwrap_or(ptr::null_mut());
    if base.is_null() {
        return;
    }
    let disabled = libc::stack_t {
        ss_sp: ptr::null_mut(),
        ss_flags: libc::SS_DISABLE,
        ss_size: 0,
    };
    // SAFETY: the thread is ending and runs no handler now; disabling its
    // alternate stack before the unmap is what keeps a late signal from being
    // delivered onto memory that is gone. `base` and the length are the pair
    // `arm_fault_stack` mapped.
    unsafe {
        if libc::sigaltstack(&disabled, ptr::null_mut()) == 0 {
            libc::munmap(base, ALT_STACK_BYTES + crate::stack::block::page_size());
        }
    }
}

#[cfg(test)]
mod tests {
    use core::sync::atomic::AtomicUsize;
    use std::sync::{Mutex, MutexGuard, PoisonError};

    use super::*;

    use crate::task::fault::resolve_task_fault;

    /// A resolver distinct from the runtime's, to be refused.
    fn decoy_resolver(_report: FaultReport) -> FaultDisposition {
        FaultDisposition::Unhandled
    }

    /// The first registration is the one the handler keeps: a later call with
    /// another resolver answers the install's verdict without replacing it.
    #[test]
    fn test_set_fault_resolver_keeps_the_first_resolver_after_a_second_call() {
        assert!(set_fault_resolver(resolve_task_fault));
        let first = RESOLVER.load(Ordering::Acquire);

        assert!(set_fault_resolver(decoy_resolver));

        assert_eq!(RESOLVER.load(Ordering::Acquire), first);
    }

    /// A recorded action with `handler` and `flags`, the rest empty.
    fn action_with(handler: libc::sighandler_t, flags: libc::c_int) -> libc::sigaction {
        // SAFETY: an all-zero `sigaction` is the empty action, a valid value.
        let mut action: libc::sigaction = unsafe { mem::zeroed() };
        action.sa_sigaction = handler;
        action.sa_flags = flags;
        action
    }

    /// The two dispositions with no code behind them are reinstalled, and a
    /// handler is called with the arity its `SA_SIGINFO` bit names.
    #[test]
    fn test_chain_of_reads_the_previous_actions_kind() {
        extern "C" fn plain(_signal: i32) {}
        let handler = plain as *const () as libc::sighandler_t;
        assert_eq!(Chain::of(&action_with(libc::SIG_DFL, 0)), Chain::Reinstall);
        assert_eq!(
            Chain::of(&action_with(libc::SIG_IGN, libc::SA_SIGINFO)),
            Chain::Reinstall
        );
        assert_eq!(
            Chain::of(&action_with(handler, libc::SA_SIGINFO)),
            Chain::WithInfo
        );
        assert_eq!(Chain::of(&action_with(handler, 0)), Chain::Plain);
    }

    /// A declined fault reaches the handler that held the signal before, with
    /// the delivery the kernel made to this one.
    #[test]
    fn test_chain_to_calls_the_previous_siginfo_handler_with_the_delivery() {
        static SEEN_SIGNAL: AtomicUsize = AtomicUsize::new(0);
        static SEEN_INFO: AtomicUsize = AtomicUsize::new(0);
        extern "C" fn previous(signal: i32, info: *mut libc::siginfo_t, _context: *mut c_void) {
            SEEN_SIGNAL.store(signal as usize, Ordering::SeqCst);
            SEEN_INFO.store(info as usize, Ordering::SeqCst);
        }
        let action = action_with(
            previous as *const () as libc::sighandler_t,
            libc::SA_SIGINFO,
        );
        let info = 0x1000 as *mut libc::siginfo_t;
        // SAFETY: the handler chained to is this test's, which records the two
        // words and dereferences neither, so a stand-in delivery is enough.
        unsafe { chain_to(&action, libc::SIGSEGV, info, ptr::null_mut()) };
        assert_eq!(SEEN_SIGNAL.load(Ordering::SeqCst), libc::SIGSEGV as usize);
        assert_eq!(SEEN_INFO.load(Ordering::SeqCst), 0x1000);
    }

    /// A one-argument handler is called with the signal alone.
    #[test]
    fn test_chain_to_calls_a_previous_plain_handler() {
        static SEEN_SIGNAL: AtomicUsize = AtomicUsize::new(0);
        extern "C" fn previous(signal: i32) {
            SEEN_SIGNAL.store(signal as usize, Ordering::SeqCst);
        }
        let action = action_with(previous as *const () as libc::sighandler_t, 0);
        // SAFETY: as above — the handler reads nothing but the signal number.
        unsafe { chain_to(&action, libc::SIGBUS, ptr::null_mut(), ptr::null_mut()) };
        assert_eq!(SEEN_SIGNAL.load(Ordering::SeqCst), libc::SIGBUS as usize);
    }

    /// An ignored signal is put back rather than replaced by the default: the
    /// disposition the process chose is the one the re-executed fault meets.
    /// Asked of `SIGUSR2`, which no fault raises and nothing in this crate
    /// handles, so the test never touches the two signals the runtime owns.
    #[test]
    fn test_chain_to_reinstalls_an_ignored_disposition() {
        let _sigusr2 = sigusr2_disposition();
        let ignored = action_with(libc::SIG_IGN, 0);
        // SAFETY: re-installing a disposition for a signal no test delivers;
        // `info` and `context` are unread on this path.
        unsafe { chain_to(&ignored, libc::SIGUSR2, ptr::null_mut(), ptr::null_mut()) };
        let mut now: libc::sigaction = action_with(libc::SIG_DFL, 0);
        // SAFETY: a query — a null new action changes nothing.
        let queried = unsafe { libc::sigaction(libc::SIGUSR2, ptr::null(), &mut now) } == 0;
        // SAFETY: putting `SIGUSR2` back to its default for the rest of the run.
        unsafe { libc::signal(libc::SIGUSR2, libc::SIG_DFL) };
        assert!(queried);
        assert_eq!(now.sa_sigaction, libc::SIG_IGN);
    }

    /// Serialises the tests that rewrite `SIGUSR2`'s disposition, which is
    /// process-wide while the test harness runs tests on several threads.
    fn sigusr2_disposition() -> MutexGuard<'static, ()> {
        static SIGUSR2: Mutex<()> = Mutex::new(());
        SIGUSR2.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// `SIGUSR2`'s current handler address.
    fn sigusr2_handler() -> libc::sighandler_t {
        let mut now = action_with(libc::SIG_DFL, 0);
        // SAFETY: a query — a null new action changes nothing.
        unsafe { libc::sigaction(libc::SIGUSR2, ptr::null(), &mut now) };
        now.sa_sigaction
    }

    /// A one-shot handler runs with the default already back in place, as the
    /// kernel would have run it: otherwise a handler that returns re-executes
    /// the fault into this module's action, which hands it to the same handler
    /// again, and the process never leaves the loop.
    #[test]
    fn test_chain_to_resets_a_one_shot_action_before_its_handler() {
        static SEEN_DEFAULT: AtomicBool = AtomicBool::new(false);
        extern "C" fn previous(_signal: i32, _info: *mut libc::siginfo_t, _context: *mut c_void) {
            SEEN_DEFAULT.store(sigusr2_handler() == libc::SIG_DFL, Ordering::SeqCst);
        }
        let _sigusr2 = sigusr2_disposition();
        // SAFETY: a disposition for a signal no test delivers, so the chained
        // handler's query reads something other than the default unless the
        // reset happened.
        unsafe { libc::signal(libc::SIGUSR2, libc::SIG_IGN) };
        let one_shot = action_with(
            previous as *const () as libc::sighandler_t,
            libc::SA_SIGINFO | libc::SA_RESETHAND,
        );
        // SAFETY: the handler chained to reads neither `info` nor `context`.
        unsafe { chain_to(&one_shot, libc::SIGUSR2, ptr::null_mut(), ptr::null_mut()) };
        let after = sigusr2_handler();
        // SAFETY: putting `SIGUSR2` back to its default for the rest of the run.
        unsafe { libc::signal(libc::SIGUSR2, libc::SIG_DFL) };
        assert!(
            SEEN_DEFAULT.load(Ordering::SeqCst),
            "a SA_RESETHAND handler ran with the previous disposition still installed"
        );
        assert_eq!(after, libc::SIG_DFL, "the one-shot action came back");
    }

    /// `SA_NODEFER` delivers with the signal unblocked, and the thread's own
    /// mask is what it was once the handler returns. Run on a thread of its
    /// own, since it blocks a signal on the thread that runs it.
    #[test]
    fn test_chain_to_honours_nodefer_and_restores_the_mask() {
        static SEEN_BLOCKED: AtomicBool = AtomicBool::new(true);
        fn sigusr2_blocked() -> bool {
            // SAFETY: an all-zero `sigset_t` is a valid out-parameter.
            let mut mask: libc::sigset_t = unsafe { mem::zeroed() };
            // SAFETY: a query — a null new set changes nothing.
            unsafe { libc::pthread_sigmask(libc::SIG_BLOCK, ptr::null(), &mut mask) };
            // SAFETY: `mask` was filled by the query above.
            unsafe { libc::sigismember(&mask, libc::SIGUSR2) == 1 }
        }
        extern "C" fn previous(_signal: i32) {
            SEEN_BLOCKED.store(sigusr2_blocked(), Ordering::SeqCst);
        }
        std::thread::spawn(|| {
            // SAFETY: an all-zero `sigset_t` is a valid out-parameter.
            let mut only: libc::sigset_t = unsafe { mem::zeroed() };
            // SAFETY: `only` is a live local; the mask change is this thread's.
            unsafe {
                libc::sigemptyset(&mut only);
                libc::sigaddset(&mut only, libc::SIGUSR2);
                libc::pthread_sigmask(libc::SIG_BLOCK, &only, ptr::null_mut());
            }
            let action = action_with(
                previous as *const () as libc::sighandler_t,
                libc::SA_NODEFER,
            );
            // SAFETY: the handler chained to reads only the signal number, and
            // `SA_RESETHAND` is not set, so no disposition is touched.
            unsafe { chain_to(&action, libc::SIGUSR2, ptr::null_mut(), ptr::null_mut()) };
            assert!(
                !SEEN_BLOCKED.load(Ordering::SeqCst),
                "a SA_NODEFER handler ran with its signal blocked"
            );
            assert!(sigusr2_blocked(), "the thread's mask was not put back");
        })
        .join()
        .expect("the mask probe thread");
    }
}

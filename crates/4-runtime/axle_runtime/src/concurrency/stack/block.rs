//! A task's stack: address space reserved, its top committed, the rest grown
//! on demand.
//!
//! **Reserve / commit / let the fault grow it** is the mechanism, and the reason
//! it is not a copied stack: growing a copy needs every interior pointer in the
//! live frames relocated, which needs stack maps — and this compiler has no
//! unwinder to say where they are, because its exceptions are *polled*
//! (`axle_codegen::hir_codegen::exceptions`). A reserved region needs neither:
//! the fault that reaches the guard commits the next page and the faulting
//! instruction resumes, at one `mprotect` per boundary crossed rather than a
//! `memcpy`, and the resident set stays at the initial commit until the task
//! actually descends.
//!
//! ```text
//!   limit   ─ highest address (base + reserved)
//!   committed [ PROT_READ | PROT_WRITE ]                ← grows down
//!   top     ─ current committed boundary
//!   uncommitted [ PROT_NONE ]             ← the guard a fault lands in
//!   floor   ─ terminal guard, never committed (base + one page)
//!   base    ─ lowest address of the reservation
//! ```
//!
//! The bottom page stays uncommitted for the life of the stack: a fault at or
//! below it means the reservation is spent — a diagnosable abort naming the
//! task, never a write into the neighbouring mapping.
//!
//! # Who grows it
//!
//! On unix the runtime does: the page below `top` is `PROT_NONE`, the fault
//! reaches [`crate::stack::grow`]'s handler on the thread's alternate signal
//! stack, and the handler commits down to the faulting page.
//!
//! Windows grows it itself, and must: it dispatches an exception on the stack
//! that faulted — the record and the context are pushed just below the
//! faulting stack pointer — so a handler asked to grow a stack whose next page
//! is not committed has nowhere to run. The stack is therefore laid out the way
//! the kernel lays out a thread's own: a `PAGE_GUARD` page directly below the
//! committed top, and a [`PlatformExtent`] that the switch writes into
//! `TEB.StackBase` / `StackLimit` / `DeallocationStack`. The memory manager then
//! commits the guard, re-arms the page below it and moves `StackLimit` down on
//! every descent with no user-mode handler involved, as it does for a fiber.
//! The runtime learns how far the task went only when the task switches out and
//! the switch saves the live `StackLimit` back — which is what
//! [`Stack::observe_platform_limit`] reads before a spent stack is reset.
//!
//! Entry: [`Stack::reserve`] maps `reserved` bytes unreadable and commits the
//! top `initial_commit`. Exit: `Drop` releases the whole reservation.
//!
//! [`Stack::prepare_resume`] is the bridge to the other half: it writes the frame
//! a plain context switch consumes, so a task that has never run is reached by
//! the same restore as one suspended a thousand times.

use core::ptr::NonNull;

use crate::stack::switch::RESUME_ALIGNMENT;

/// Address space a task's stack reserves by default.
///
/// A design bound: the depth a runaway recursion may reach before the abort.
/// Reserving rather than committing is what makes it cost no resident memory,
/// and [`StackLayout`] carries the value so a runtime start can choose its own.
pub(crate) const DEFAULT_RESERVED_BYTES: usize = 1024 * 1024;

/// Bytes committed at the top when a stack is reserved by default.
///
/// Enough for the resume frame plus a task's first frames; the rest is committed
/// on fault.
pub(crate) const DEFAULT_INITIAL_COMMIT_BYTES: usize = 16 * 1024;

// A resume frame's base is its anchor minus `CONTEXT_WORDS` words, and the anchor
// is the stack pointer the restore leaves behind — so the frame steps in whole
// alignment units, and an odd count would misalign both it and the entry's call.
const _: () = assert!(crate::stack::switch::CONTEXT_WORDS.is_multiple_of(2));

/// Why [`Stack::extend_commit_down`] refused to commit: the reservation itself
/// bounded the request, or the request was inside it and the platform said no.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CommitRefusal {
    /// Not a whole page, or it would reach the terminal guard.
    OutOfReservation,
    /// Inside the reservation, and refused by the platform.
    PlatformRefused,
}

/// How much address space a stack reserves, and how much of it starts usable.
///
/// A named pair rather than two positional `usize`s — same-typed opposites
/// (reservation the ceiling, commit the floor) — so an inverted call under-reserves.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct StackLayout {
    /// Total address space mapped, a multiple of the page size.
    pub reserved: usize,
    /// Bytes committed at the high end, a multiple of the page size.
    pub initial_commit: usize,
}

impl StackLayout {
    /// The layout a task's stack gets when its spawner expresses no preference.
    pub(crate) const DEFAULT: StackLayout = StackLayout {
        reserved: DEFAULT_RESERVED_BYTES,
        initial_commit: DEFAULT_INITIAL_COMMIT_BYTES,
    };

    /// Round both sizes up to whole pages, refusing a pair that leaves no room
    /// to grow into.
    ///
    /// Refused rather than clamped: a clamp would answer a request for a larger
    /// reservation with a smaller one, and the caller would never learn that the
    /// deep recursion it sized for is the one that aborts.
    ///
    /// Two pages must stay uncommitted — the terminal guard, and one guard page
    /// for the first fault to land in. A layout that cannot spare them is one
    /// whose first descent would fault somewhere that is not a guard.
    pub(crate) fn normalized(self, page: usize) -> Option<StackLayout> {
        let page_mask = page.checked_sub(1)?;
        let reserved = self.reserved.checked_add(page_mask)? & !page_mask;
        let initial_commit = self.initial_commit.checked_add(page_mask)? & !page_mask;
        if initial_commit == 0 {
            return None;
        }
        let headroom = reserved.checked_sub(initial_commit)?;
        if headroom < 2 * page {
            return None;
        }
        Some(StackLayout {
            reserved,
            initial_commit,
        })
    }
}

impl Default for StackLayout {
    fn default() -> Self {
        StackLayout::DEFAULT
    }
}

/// The three bounds a stack describes to the thread that runs on it — the
/// words the Windows switch arms write into the TEB, and a record the unix arms
/// carry without reading.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct PlatformExtent {
    /// One past the highest address — `TEB.StackBase`.
    pub(crate) base: usize,
    /// The lowest address the thread may touch without asking the platform for
    /// more — `TEB.StackLimit`. On Windows the committed top, with the guard
    /// page right below it; on unix the terminal guard, since the runtime and
    /// not the kernel grows the stack there.
    pub(crate) limit: usize,
    /// The lowest address of the reservation — `TEB.DeallocationStack`, the
    /// bound the Windows memory manager grows a guarded stack down to.
    pub(crate) reservation: usize,
}

/// A reserved stack region a task runs on.
///
/// `top` moves down as pages are committed, and every reader takes it from
/// [`Stack::top`] rather than recomputing it, so the two cannot drift.
#[derive(Debug)]
pub(crate) struct Stack {
    /// Lowest address of the reservation. Never null once reserved.
    base: NonNull<u8>,
    /// Total mapped bytes.
    reserved: usize,
    /// Bytes currently committed at the high end.
    committed: usize,
    /// Committed bytes a [`Stack::reset`] returns the stack to.
    initial_commit: usize,
    /// The platform's page size, so no caller re-asks for it mid-growth.
    page: usize,
}

impl Stack {
    /// Map a fresh reservation and commit its top.
    ///
    /// `None` when the platform refuses the mapping or the layout leaves no room to
    /// grow — a refusal the caller may answer by trying a smaller layout, so nothing
    /// here aborts on it.
    pub(crate) fn reserve(layout: StackLayout) -> Option<Stack> {
        let page = page_size();
        let layout = layout.normalized(page)?;
        let base = sys::reserve(layout.reserved)?;
        let commit_at = region_top(base, layout.reserved, layout.initial_commit);
        if !sys::commit(commit_at, layout.initial_commit) || !sys::arm_growth(commit_at, page) {
            // SAFETY: `base` and `layout.reserved` are the pair `sys::reserve`
            // returned above, and this path unmaps it instead of keeping it.
            unsafe { sys::release(base, layout.reserved) };
            return None;
        }
        Some(Stack {
            base,
            reserved: layout.reserved,
            committed: layout.initial_commit,
            initial_commit: layout.initial_commit,
            page,
        })
    }

    /// Lowest address of the reservation — the terminal guard sits just above.
    pub(crate) fn base(&self) -> usize {
        self.base.as_ptr() as usize
    }

    /// Total mapped bytes.
    pub(crate) fn reserved(&self) -> usize {
        self.reserved
    }

    /// Bytes committed at the high end.
    #[cfg(test)]
    pub(crate) fn committed(&self) -> usize {
        self.committed
    }

    /// Committed bytes on reservation — the count a [`Stack::reset`] returns to.
    pub(crate) fn initial_commit(&self) -> usize {
        self.initial_commit
    }

    /// Page size this stack was sized with.
    pub(crate) fn page(&self) -> usize {
        self.page
    }

    /// The boundary between committed and uncommitted memory: the lowest
    /// address a running task may write.
    pub(crate) fn top(&self) -> usize {
        self.base() + self.reserved - self.committed
    }

    /// One past the highest address of the reservation.
    pub(crate) fn limit(&self) -> usize {
        self.base() + self.reserved
    }

    /// The bounds the switch describes this stack to the platform with.
    pub(crate) fn platform_extent(&self) -> PlatformExtent {
        PlatformExtent {
            base: self.limit(),
            limit: sys::described_limit(self.top(), self.base() + self.page()),
            reservation: self.base(),
        }
    }

    /// Take the stack limit the platform last reported for this stack — the
    /// `stack_limit` word a switch saved when the task last left it — as the
    /// committed boundary.
    ///
    /// Only Windows moves that word behind the runtime's back, so only there
    /// does it carry news; on unix the runtime's own growth path is the one
    /// writer of `committed` and the word is ignored. A value that is not a page
    /// boundary between the terminal guard and the current top is ignored too:
    /// no switch that left this stack could have written it.
    pub(crate) fn observe_platform_limit(&mut self, limit: usize) {
        if !sys::PLATFORM_GROWS_STACKS {
            return;
        }
        let floor = self.base() + self.page();
        if limit < floor || limit > self.top() || !limit.is_multiple_of(self.page()) {
            return;
        }
        self.committed = self.limit() - limit;
    }

    /// Whether `addr` lies anywhere in this stack's reservation.
    pub(crate) fn contains(&self, addr: usize) -> bool {
        (self.base()..self.limit()).contains(&addr)
    }

    /// Write the frame a task that has never run begins from, and answer the
    /// stack pointer a context must carry to resume it.
    ///
    /// The task is reached by the ordinary switch: the frame is the shape the
    /// restore half already consumes — [`CONTEXT_WORDS`](crate::stack::switch::CONTEXT_WORDS)
    /// words it pops, then the trampoline in the slot its `ret` takes — with the
    /// entry and its argument parked above, where the trampoline reads them.
    ///
    /// The frame is anchored at [`Stack::limit`], not at the growth boundary: a stack
    /// grows down, so the reservation's highest address is where a task's first frame
    /// belongs, and [`Stack::top`] is the lowest it may reach. `None` when the frame
    /// would not fit above that floor, rather than written past what is mapped.
    pub(crate) fn prepare_resume(
        &self,
        entry: extern "C" fn(*mut u8),
        arg: *mut u8,
    ) -> Option<usize> {
        let word = core::mem::size_of::<usize>();
        // The argument words sit at the top, the context block below them: the
        // restore leaves the stack pointer at the entry word, so the two are at
        // the fixed positive offsets the trampoline names.
        let anchor = self.limit().checked_sub(2 * word)? & !(RESUME_ALIGNMENT - 1);
        let base = anchor.checked_sub(crate::stack::switch::CONTEXT_WORDS * word)?;
        if base < self.top() {
            return None;
        }
        // SAFETY: `[base, anchor + 2 * word)` lies inside the committed region —
        // the check above puts `base` at or above its lowest address, and
        // `anchor` is `limit` rounded down, so the frame's top is at or below the
        // reservation's end. The base is aligned to what the writer requires.
        unsafe { crate::stack::switch::init_resume_context(base as *mut usize, entry, arg) };
        Some(base)
    }

    /// Commit `bytes` immediately below the current boundary.
    ///
    /// Refuses rather than committing into the terminal guard, so the guard the
    /// exhaustion check needs is never spent. `bytes` is page-aligned by the caller:
    /// [`Stack::grow_toward`] derives it from a page-aligned boundary and fault.
    ///
    /// The headroom is read as an `Option` rather than by subtraction: the
    /// reservation's own invariant already keeps `top` above the floor, but this
    /// is the one commit path a fault handler reaches, and a wrapped headroom
    /// there would pass the size test and map a wild range instead of reporting
    /// a spent reservation.
    pub(crate) fn extend_commit_down(&mut self, bytes: usize) -> Result<(), CommitRefusal> {
        let floor = self.base() + self.page();
        let headroom = self.top().checked_sub(floor);
        if bytes == 0
            || !bytes.is_multiple_of(self.page())
            || headroom.is_none_or(|headroom| bytes > headroom)
        {
            return Err(CommitRefusal::OutOfReservation);
        }
        let new_top = self.top() - bytes;
        if !sys::commit(new_top as *mut u8, bytes) {
            return Err(CommitRefusal::PlatformRefused);
        }
        self.committed += bytes;
        // The commit above took the guard page with it where there was one, so
        // the page below the new top is guarded again — unless that page is the
        // terminal guard, which is never committed in any form.
        if new_top - self.page() >= floor && !sys::arm_growth(new_top as *mut u8, self.page()) {
            return Err(CommitRefusal::PlatformRefused);
        }
        Ok(())
    }

    /// Return the stack to its initial commit, giving grown pages back to the
    /// platform — a protection change alone keeps them resident — so a deep
    /// task's resident set does not follow the stack into the pool. `false`
    /// when the platform refuses: the mapping no longer matches the
    /// bookkeeping, and the pool must not keep the stack.
    pub(crate) fn reset(&mut self) -> bool {
        if self.committed == self.initial_commit {
            return true;
        }
        let initial_top = self.limit() - self.initial_commit;
        let floor = self.base() + self.page();
        if !sys::decommit(floor as *mut u8, initial_top - floor)
            || !sys::arm_growth(initial_top as *mut u8, self.page)
        {
            return false;
        }
        self.committed = self.initial_commit;
        true
    }
}

impl Drop for Stack {
    fn drop(&mut self) {
        // SAFETY: `base` and `reserved` are the pair `sys::reserve` returned
        // and no other `Stack` shares the range, so this is its single release.
        unsafe { sys::release(self.base, self.reserved) };
    }
}

/// Address `initial_commit` bytes below the top of a `reserved`-byte region.
fn region_top(base: NonNull<u8>, reserved: usize, initial_commit: usize) -> *mut u8 {
    // `base + reserved - initial_commit` lies inside the reservation by the
    // layout's own invariant, `initial_commit <= reserved`.
    (base.as_ptr() as usize + reserved - initial_commit) as *mut u8
}

/// The platform's page size, read once and cached.
///
/// Read rather than assumed: a size smaller than the platform's would commit
/// less than a fault needs, so the next fault would land in the same guard. The
/// `Relaxed` load and the racing first writer are deliberate: both store one value.
pub(crate) fn page_size() -> usize {
    use core::sync::atomic::{AtomicUsize, Ordering};
    static PAGE: AtomicUsize = AtomicUsize::new(0);
    let cached = PAGE.load(Ordering::Relaxed);
    if cached != 0 {
        return cached;
    }
    let page = sys::page_size();
    PAGE.store(page, Ordering::Relaxed);
    page
}

// ── Platform seam ───────────────────────────────────────────────────────
// Each target reaches exactly one file below: reserve maps the region
// unreadable, commit makes a range writable, decommit returns it, release unmaps.

#[cfg(unix)]
#[path = "block_sys_unix.rs"]
mod sys;

#[cfg(windows)]
#[path = "block_sys_windows.rs"]
mod sys;

#[cfg(not(any(unix, windows)))]
compile_error!(
    "axle_runtime: stack has no mapping API for this target — add a `block_sys_*.rs` \
     file beside the unix and windows ones"
);

#[cfg(test)]
mod tests {
    use super::*;

    fn reserved() -> Stack {
        Stack::reserve(StackLayout::DEFAULT).expect("the platform maps a stack")
    }

    /// An entry the frame-writing tests never reach — they read the frame,
    /// nothing resumes it.
    extern "C" fn noop(_arg: *mut u8) {}

    /// Bytes a resume frame occupies: the context block the restore pops, plus
    /// the entry and argument words the trampoline reads above it.
    fn frame_bytes() -> usize {
        (crate::stack::switch::CONTEXT_WORDS + 2) * core::mem::size_of::<usize>()
    }

    /// The reservation is mapped unreadable, so the guard page a fault lands in
    /// is the mapping's own bottom — the property the growth path depends on.
    #[test]
    fn test_reserve_keeps_the_bottom_page_uncommitted() {
        let stack = reserved();
        assert_eq!(stack.base() % stack.page(), 0, "page-aligned base");
        assert_eq!(stack.reserved() % stack.page(), 0, "whole pages reserved");
        assert_eq!(stack.committed(), DEFAULT_INITIAL_COMMIT_BYTES);
        // The committed region is the high end, so `top` is `committed` bytes
        // below the limit and never reaches the terminal guard.
        assert_eq!(stack.top(), stack.limit() - stack.committed());
        assert!(stack.top() > stack.base() + stack.page());
    }

    /// Growth commits the page immediately below `top`, and no further: the
    /// guard is one page, so a fault below it is a genuine exhaustion.
    #[test]
    fn test_grow_toward_commits_exactly_the_faulting_page() {
        let mut stack = reserved();
        let page = stack.page();
        let before = stack.top();
        let outcome = stack.grow_toward(before - 1);
        assert!(matches!(
            outcome,
            crate::stack::grow::GrowOutcome::Grew { .. }
        ));
        assert_eq!(stack.top(), before - page, "one page committed");
    }

    /// A fault below the terminal guard is the reservation being spent, not a
    /// page to commit — the difference between growing and overrunning the
    /// neighbouring mapping.
    #[test]
    fn test_grow_toward_below_the_floor_is_exhaustion() {
        let mut stack = reserved();
        let outcome = stack.grow_toward(stack.base() + 1);
        assert!(matches!(
            outcome,
            crate::stack::grow::GrowOutcome::Exhausted { .. }
        ));
        assert_eq!(stack.committed(), DEFAULT_INITIAL_COMMIT_BYTES);
    }

    /// A layout committed smaller than a page cannot hold a resume frame and is
    /// refused at reservation rather than at the first switch.
    #[test]
    fn test_reserve_refuses_a_layout_with_no_headroom() {
        let layout = StackLayout {
            reserved: 8192,
            initial_commit: 4096,
        };
        assert!(Stack::reserve(layout).is_none());
    }

    /// A fresh task's resume frame is written in the committed top, on the
    /// boundary its entry is called from — the two properties the switch and
    /// the trampoline both read it with.
    #[test]
    fn test_prepare_resume_lays_the_frame_in_the_committed_top() {
        let stack = reserved();
        let sp = stack
            .prepare_resume(noop, core::ptr::null_mut())
            .expect("a default stack has room for a resume frame");
        assert_eq!(sp % 16, 0, "the trampoline is called from the frame's base");
        assert!(stack.contains(sp), "the frame is in the task's own stack");
        assert!(
            sp >= stack.top(),
            "the whole frame lies in committed memory"
        );
        assert!(
            sp + frame_bytes() <= stack.limit(),
            "and inside the reservation"
        );
    }

    /// The frame is anchored at the reservation's high end, so it does not move
    /// when the stack grows: what a growth buys the task is room *below* its
    /// first frame, which is why the entry's own frames fault into the guard
    /// rather than into the frame already written.
    #[test]
    fn test_prepare_resume_frame_does_not_move_with_a_growth() {
        let mut stack = reserved();
        let before = stack
            .prepare_resume(noop, core::ptr::null_mut())
            .expect("room for a frame at the initial commit");
        stack.grow_toward(stack.top() - 1);
        let after = stack
            .prepare_resume(noop, core::ptr::null_mut())
            .expect("room for a frame after a growth");
        assert_eq!(after, before, "the anchor is the limit, not the boundary");
        assert!(stack.top() < after, "the growth is below the frame");
    }

    /// A layout committed to a single page still holds a resume frame — the
    /// narrowest stack the type admits, and the boundary the fit check guards.
    #[test]
    fn test_prepare_resume_fits_a_one_page_commit() {
        let page = page_size();
        let layout = StackLayout {
            reserved: 4 * page,
            initial_commit: page,
        };
        let stack = Stack::reserve(layout).expect("the platform maps a stack");
        let sp = stack
            .prepare_resume(noop, core::ptr::null_mut())
            .expect("a resume frame is smaller than a page");
        assert!(sp >= stack.top() && sp + frame_bytes() <= stack.limit());
    }

    /// A commit the reservation itself cannot hold is refused as such, which is the
    /// answer the fault path reads to tell a spent stack apart from a platform that
    /// said no: collapsing the two would send the reader to the wrong fix.
    #[test]
    fn test_extend_commit_down_refuses_a_request_the_reservation_cannot_hold() {
        let mut stack = reserved();
        let committed = stack.committed();
        let headroom = stack.top() - stack.base() - stack.page();
        assert_eq!(
            stack.extend_commit_down(headroom + stack.page()),
            Err(CommitRefusal::OutOfReservation),
            "reaching the terminal guard is the reservation's answer, not the platform's"
        );
        assert_eq!(
            stack.extend_commit_down(stack.page() + 1),
            Err(CommitRefusal::OutOfReservation),
            "nor is a part-page commit the platform's to refuse"
        );
        assert_eq!(stack.committed(), committed, "a refusal commits nothing");
    }

    /// A reset returns a stack to its initial commit, so a reused stack does
    /// not carry the previous task's committed resident set.
    #[test]
    fn test_reset_returns_to_the_initial_commit() {
        let mut stack = reserved();
        let page = stack.page();
        for _ in 0..4 {
            stack.grow_toward(stack.top() - 1);
        }
        assert!(stack.committed() > DEFAULT_INITIAL_COMMIT_BYTES);
        assert_eq!(stack.top(), stack.limit() - stack.committed());
        let grown_top = stack.top();
        assert!(stack.reset(), "the platform re-protects the grown pages");
        assert_eq!(stack.committed(), DEFAULT_INITIAL_COMMIT_BYTES);
        assert_eq!(stack.top(), grown_top + 4 * page);
    }

    /// The pages a reset takes back leave the resident set: re-protecting them
    /// alone would keep a deep task's memory charged to every shallow task that
    /// reuses the stack.
    #[cfg(target_os = "linux")]
    #[test]
    fn test_reset_releases_the_grown_pages_from_the_resident_set() {
        let mut stack = reserved();
        let page = stack.page();
        for _ in 0..4 {
            assert!(matches!(
                stack.grow_toward(stack.top() - 1),
                crate::stack::grow::GrowOutcome::Grew { .. }
            ));
        }
        let grown = stack.top();
        // SAFETY: `[grown, grown + 4 pages)` was committed read-write just above.
        unsafe { core::ptr::write_bytes(grown as *mut u8, 0xA5, 4 * page) };
        let resident = |at: usize| {
            let mut vec = 0u8;
            // SAFETY: `at` is a page-aligned address inside this test's own
            // mapping, and `vec` holds the one byte a one-page query writes.
            let rc = unsafe { libc::mincore(at as *mut libc::c_void, page, &mut vec) };
            assert_eq!(rc, 0, "mincore answers for a mapped page");
            vec & 1 == 1
        };
        assert!(resident(grown), "a written page is resident");
        assert!(stack.reset());
        assert!(!resident(grown), "a reset gives the grown pages back");
    }

    /// On Windows the reset hands the grown pages back to the reservation and
    /// guards the page below the initial commit again, so the memory manager can
    /// grow the next task that runs on the stack.
    #[cfg(windows)]
    #[test]
    fn test_reset_decommits_and_re_guards_on_windows() {
        #[repr(C)]
        struct MemoryBasicInformation {
            base_address: *mut core::ffi::c_void,
            allocation_base: *mut core::ffi::c_void,
            allocation_protect: u32,
            partition_id: u16,
            region_size: usize,
            state: u32,
            protect: u32,
            kind: u32,
        }
        extern "system" {
            fn VirtualQuery(
                at: *const core::ffi::c_void,
                info: *mut MemoryBasicInformation,
                len: usize,
            ) -> usize;
        }
        const MEM_COMMIT: u32 = 0x1000;
        const MEM_RESERVE: u32 = 0x2000;
        const PAGE_GUARD: u32 = 0x100;
        fn query(at: usize) -> MemoryBasicInformation {
            // SAFETY: an all-zero `MEMORY_BASIC_INFORMATION` is a valid value
            // of a plain C struct, overwritten by the query below.
            let mut info: MemoryBasicInformation = unsafe { core::mem::zeroed() };
            // SAFETY: `info` is live and sized for the call.
            let n = unsafe {
                VirtualQuery(
                    at as *const core::ffi::c_void,
                    &mut info,
                    core::mem::size_of::<MemoryBasicInformation>(),
                )
            };
            assert_ne!(n, 0, "VirtualQuery answers for an address in a reservation");
            info
        }

        let mut stack = reserved();
        let page = stack.page();
        let initial_top = stack.top();
        let guard = query(initial_top - page);
        assert_eq!(
            guard.state, MEM_COMMIT,
            "a fresh stack commits its guard page"
        );
        assert_ne!(guard.protect & PAGE_GUARD, 0, "and guards it");
        for _ in 0..4 {
            stack.grow_toward(stack.top() - 1);
        }
        assert!(stack.reset());
        let released = query(initial_top - 3 * page);
        assert_eq!(released.state, MEM_RESERVE, "a grown page is decommitted");
        let guard = query(initial_top - page);
        assert_eq!(guard.state, MEM_COMMIT);
        assert_ne!(guard.protect & PAGE_GUARD, 0, "the guard page is re-armed");
    }

    /// The limit the platform reports back is taken as the committed boundary
    /// only where the platform grows the stack, and only when it is a boundary
    /// this stack could have reached.
    #[test]
    fn test_observe_platform_limit_takes_only_a_reachable_boundary() {
        let mut stack = reserved();
        let page = stack.page();
        let before = stack.committed();
        stack.observe_platform_limit(stack.base());
        assert_eq!(stack.committed(), before, "below the floor is ignored");
        stack.observe_platform_limit(stack.limit());
        assert_eq!(stack.committed(), before, "above the top is ignored");
        stack.observe_platform_limit(stack.top() - page - 1);
        assert_eq!(stack.committed(), before, "a non-boundary is ignored");
        let deeper = stack.top() - 3 * page;
        stack.observe_platform_limit(deeper);
        if sys::PLATFORM_GROWS_STACKS {
            assert_eq!(stack.top(), deeper, "the platform's growth is recorded");
        } else {
            assert_eq!(stack.committed(), before, "unix owns its own bookkeeping");
        }
    }

    /// The extent described to the platform spans the reservation, and its low
    /// end is the one the platform's grower — the kernel or the runtime —
    /// starts from.
    #[test]
    fn test_platform_extent_describes_the_reservation() {
        let stack = reserved();
        let extent = stack.platform_extent();
        assert_eq!(extent.base, stack.limit());
        assert_eq!(extent.reservation, stack.base());
        if sys::PLATFORM_GROWS_STACKS {
            assert_eq!(extent.limit, stack.top(), "the kernel grows from the top");
        } else {
            assert_eq!(
                extent.limit,
                stack.base() + stack.page(),
                "the runtime grows down to the terminal guard"
            );
        }
    }
}

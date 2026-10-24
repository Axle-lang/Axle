//! The Windows activation-context stack a task carries, and where the thread
//! keeps the pointer to it.
//!
//! Foreign code that activates a side-by-side context pushes a frame on the
//! activation-context stack the TEB points at, and pops it on deactivation by
//! cookie. Tasks of one thread that shared that one stack would pop each
//! other's frames the moment one suspended between an activation and its
//! deactivation, so every task owns a stack of its own and the switch exchanges
//! the pointer along with the stack bounds.
//!
//! Entry: [`ActivationContextStack::attach`] runs once, on the block's final
//! address, before the task is first switched to. Exit: the returned word is a
//! valid `TEB.ActivationContextStackPointer` for as long as the block lives.
//!
//! A task starts on an empty stack: it does not inherit the activation context
//! active on the carrier thread that first runs it.
//!
//! The stack is built by hand, not by the loader's allocation routine, and the
//! counters are seeded the way the loader seeds its own: cookie sequence from
//! one, and a stack id that is non-zero and distinct per stack.
//!
//! # Releasing the frames the loader pushed on it
//!
//! An activation pushes a frame on this stack, and a deactivation only caches it
//! there: the frames, and the blocks the loader keeps in the cache between two
//! activations, are the loader's own allocations, and only the loader's
//! deallocation routine drops the `ACTIVATION_CONTEXT` reference each active
//! frame holds. A task cancelled between an activation and its deactivation
//! never calls `DeactivateActCtx`, so [`ActivationContextStack::release`] hands
//! the stack to that routine at block teardown, through [`Drop`]. A stack
//! nothing was pushed on — every task that never touches an activation context —
//! reaches neither the lookup nor the allocation: the check is a null test and a
//! list test.
//!
//! The routine is never given a block a task owns. It is handed a copy of the
//! structure on the process heap, the heap its own frames come from
//! ([`activation_release`]), so the only thing a wrong ownership rule can cost
//! is that copy.

use core::sync::atomic::{AtomicU32, Ordering};

use super::activation_release;

/// The id the next attached stack takes; starts at one because the loader's own
/// stacks never carry a zero id.
static NEXT_STACK_ID: AtomicU32 = AtomicU32::new(FIRST_STACK_ID);

/// The first `StackId` handed out.
const FIRST_STACK_ID: u32 = 1;

/// The first `NextCookieSequenceNumber` of a stack: the loader mints cookies
/// from one.
const FIRST_COOKIE_SEQUENCE_NUMBER: u32 = 1;

/// Size in bytes of the 64-bit `ACTIVATION_CONTEXT_STACK`.
const ACTIVATION_CONTEXT_STACK_SIZE: usize = 0x28;

/// Byte offset of `NextCookieSequenceNumber` in the 64-bit
/// `ACTIVATION_CONTEXT_STACK`, right after `Flags`.
const NEXT_COOKIE_SEQUENCE_NUMBER_OFFSET: usize = 0x1C;

/// Byte offset of `StackId` in the 64-bit `ACTIVATION_CONTEXT_STACK`, right
/// after `NextCookieSequenceNumber`.
const STACK_ID_OFFSET: usize = 0x20;

/// Byte offset of `FrameListCache` in the 64-bit `ACTIVATION_CONTEXT_STACK`,
/// right after the pointer-sized `ActiveFrame`.
const FRAME_LIST_CACHE_OFFSET: usize = 0x08;

/// Byte offset of `Flags` in the 64-bit `ACTIVATION_CONTEXT_STACK`, right after
/// the two-pointer `FrameListCache`.
const FLAGS_OFFSET: usize = 0x18;

/// The Windows `LIST_ENTRY`: the links of a circular doubly linked list, which
/// is also the shape of a list head.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct ListEntry {
    /// `Flink`: the next entry.
    forward: usize,
    /// `Blink`: the previous entry.
    backward: usize,
}

impl ListEntry {
    /// A head nothing has linked yet: both links null.
    const UNLINKED: ListEntry = ListEntry {
        forward: 0,
        backward: 0,
    };

    /// An empty list whose head lives at `head`: both links name the head
    /// itself.
    const fn empty_at(head: usize) -> ListEntry {
        ListEntry {
            forward: head,
            backward: head,
        }
    }
}

/// The 64-bit `ACTIVATION_CONTEXT_STACK` the loader's activation routines
/// maintain: the innermost active frame, a cache list of free frames, and the
/// counters that mint cookies.
#[repr(C)]
#[allow(
    dead_code,
    reason = "the OS loader reads these fields; the runtime only seeds the counters, and walks the frame and cache words when it releases them"
)]
pub(crate) struct ActivationContextStack {
    /// The innermost active frame; null while nothing is activated.
    active_frame: usize,
    /// `FrameListCache`, a list head: empty means both links name the head
    /// itself, which is why the stack must be at its final address before
    /// [`Self::attach`].
    frame_list_cache: ListEntry,
    /// `Flags`.
    flags: u32,
    /// `NextCookieSequenceNumber`.
    next_cookie_sequence_number: u32,
    /// `StackId`.
    stack_id: u32,
    /// Tail padding the 64-bit layout carries, named so the struct has none
    /// the compiler would leave undefined.
    padding: u32,
}

// The offsets above are the structure's own; a field edit that moved one would
// hand the loader a stack it reads at the wrong place.
const _: () =
    assert!(core::mem::size_of::<ActivationContextStack>() == ACTIVATION_CONTEXT_STACK_SIZE);
const _: () = assert!(
    core::mem::offset_of!(ActivationContextStack, frame_list_cache) == FRAME_LIST_CACHE_OFFSET
);
const _: () = assert!(core::mem::offset_of!(ActivationContextStack, flags) == FLAGS_OFFSET);
const _: () = assert!(
    core::mem::offset_of!(ActivationContextStack, next_cookie_sequence_number)
        == NEXT_COOKIE_SEQUENCE_NUMBER_OFFSET
);
const _: () = assert!(core::mem::offset_of!(ActivationContextStack, stack_id) == STACK_ID_OFFSET);

impl ActivationContextStack {
    /// A stack with no frame, cookie numbering at its first value and no id yet.
    /// Its cache list is not yet a valid empty list, nor its id set:
    /// [`Self::attach`] finishes both once the address is final.
    pub(crate) const fn empty() -> ActivationContextStack {
        ActivationContextStack {
            active_frame: 0,
            frame_list_cache: ListEntry::UNLINKED,
            flags: 0,
            next_cookie_sequence_number: FIRST_COOKIE_SEQUENCE_NUMBER,
            stack_id: 0,
            padding: 0,
        }
    }

    /// Make the stack empty-and-usable at its current address and return the
    /// word a context carries for it.
    ///
    /// The address must not change afterwards: the cache list links point at
    /// the stack itself. Called once, on a stack [`Self::empty`] built: a second
    /// call over a stack that has been used would overwrite its cache list.
    pub(crate) fn attach(&mut self) -> usize {
        debug_assert!(
            self.active_frame == 0 && self.frame_list_cache == ListEntry::UNLINKED,
            "attach runs once, on a stack no activation has touched"
        );
        let head = core::ptr::addr_of_mut!(self.frame_list_cache) as usize;
        self.frame_list_cache = ListEntry::empty_at(head);
        // A wrapped counter would hand out zero; the id is skipped over it.
        self.stack_id = match NEXT_STACK_ID.fetch_add(1, Ordering::Relaxed) {
            0 => NEXT_STACK_ID.fetch_add(1, Ordering::Relaxed),
            id => id,
        };
        core::ptr::addr_of_mut!(*self) as usize
    }

    /// Whether anything the loader allocated is still on this stack: a frame an
    /// activation pushed, or a block it cached between two activations.
    pub(crate) fn has_frames(&self) -> bool {
        if self.active_frame != 0 {
            return true;
        }
        self.frame_list_cache != ListEntry::UNLINKED && !self.cache_is_empty()
    }

    /// Whether the cache list names no block.
    fn cache_is_empty(&self) -> bool {
        let head = core::ptr::addr_of!(self.frame_list_cache) as usize;
        self.frame_list_cache == ListEntry::empty_at(head)
    }

    /// Hand the frames the loader pushed on this stack back to the loader's own
    /// deallocation routine.
    ///
    /// A frame's `ACTIVATION_CONTEXT` reference is the loader's to drop and the
    /// blocks are its to free; a task cancelled between an activation and its
    /// deactivation reaches no `DeactivateActCtx`, so this call is the only one
    /// that releases them. A stack nothing was pushed on is answered without
    /// touching the loader at all.
    pub(crate) fn release(&mut self) -> Release {
        if !self.has_frames() {
            return Release::Empty;
        }
        let Some(deallocate) = activation_release::loader_deallocation() else {
            return Release::Retained;
        };
        // The routine frees the blocks it walks, and whether it also frees the
        // structure it is given is not stated anywhere this crate can read. It
        // is therefore handed a copy on the process heap rather than the block
        // a task owns, and the copy's list head is re-anchored on it below.
        let previous_head = core::ptr::addr_of!(self.frame_list_cache) as usize;
        // SAFETY: `handover_memory` answers a fresh block or null, and a
        // non-null one is at least `size_of::<Self>()` bytes with this
        // structure's alignment, so the copy stays inside both blocks.
        let source: *mut ActivationContextStack = self;
        let copy = unsafe {
            let block = activation_release::handover_memory(core::mem::size_of::<Self>());
            if block.is_null() {
                return Release::Retained;
            }
            let copy = block.cast::<ActivationContextStack>();
            core::ptr::copy_nonoverlapping(source, copy, 1);
            copy
        };
        // SAFETY: `copy` is the block written just above, aliased by nothing.
        unsafe { (*copy).anchor_cache_at_handover(previous_head) };
        // SAFETY: `copy` describes the frames the loader pushed on this stack —
        // the active chain and the cache list name the loader's own structures,
        // which the copy left where they were — so the loader's deallocation
        // routine releases exactly those frames, and the block it may free is
        // the copy's.
        unsafe { deallocate(copy.cast()) };
        self.clear();
        #[cfg(test)]
        HANDOVERS.with(|count| count.set(count.get() + 1));
        Release::HandedToLoader
    }

    /// Re-anchor the cache list on this structure's own head, once the structure
    /// has been copied away from the address the list was linked to.
    ///
    /// A `LIST_ENTRY` is circular through its head: the first and last cached
    /// blocks still name the copy's predecessor, so the loader's walk would not
    /// meet the head again after the last block.
    fn anchor_cache_at_handover(&mut self, previous_head: usize) {
        let head = core::ptr::addr_of_mut!(self.frame_list_cache) as usize;
        let cache = self.frame_list_cache;
        if cache == ListEntry::UNLINKED
            || (cache.forward == previous_head && cache.backward == previous_head)
        {
            self.frame_list_cache = ListEntry::empty_at(head);
            return;
        }
        // SAFETY: a cached block's links are the `LIST_ENTRY` its head names
        // directly, not the block it hangs on, and both ends belong to the
        // loader, which nothing has freed while the stack was live.
        unsafe {
            (*(cache.forward as *mut ListEntry)).backward = head;
            (*(cache.backward as *mut ListEntry)).forward = head;
        }
    }

    /// Forget the frames: the release handed them on, so nothing this structure
    /// describes is live any more.
    fn clear(&mut self) {
        let head = core::ptr::addr_of_mut!(self.frame_list_cache) as usize;
        self.active_frame = 0;
        self.frame_list_cache = ListEntry::empty_at(head);
    }
}

impl Drop for ActivationContextStack {
    /// The frames go with the block: a task cancelled between an activation and
    /// its deactivation, or a thread ending with one parked, never reaches a
    /// deactivation of its own — see [`ActivationContextStack::release`].
    fn drop(&mut self) {
        self.release();
    }
}

/// What [`ActivationContextStack::release`] did with the frames on the stack.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Release {
    /// Nothing was pushed on the stack: it named no frame and no cached block.
    Empty,
    /// The loader's deallocation routine took the frames over.
    HandedToLoader,
    /// Frames are still on the stack. Either this host's `ntdll` does not
    /// export the routine or the process heap refused the block it is handed;
    /// they are left where they are rather than freed by a guess.
    Retained,
}

#[cfg(test)]
thread_local! {
    /// How many stacks this thread has handed to the loader's deallocation
    /// routine. The state a release empties dies with the stack it belonged to,
    /// so a test that drops a stack reads the handover here.
    static HANDOVERS: core::cell::Cell<usize> = const { core::cell::Cell::new(0) };
}

/// How many stacks this thread has handed to the loader's deallocation routine.
#[cfg(test)]
pub(crate) fn handovers() -> usize {
    HANDOVERS.with(core::cell::Cell::get)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_attach_links_an_empty_cache_list_and_returns_the_stack_address() {
        let mut stack = ActivationContextStack::empty();
        let word = stack.attach();
        let head = core::ptr::addr_of!(stack.frame_list_cache) as usize;
        assert_eq!(word, core::ptr::addr_of!(stack) as usize);
        assert_eq!(stack.frame_list_cache, ListEntry::empty_at(head));
        assert_eq!(stack.active_frame, 0, "nothing is activated");
        assert_eq!(stack.flags, 0);
        assert_eq!(
            stack.next_cookie_sequence_number,
            FIRST_COOKIE_SEQUENCE_NUMBER
        );
        assert_ne!(stack.stack_id, 0, "the loader never mints a zero stack id");
    }

    /// Two stacks the loader tells apart by id must not share one.
    #[test]
    fn test_attach_gives_each_stack_a_distinct_nonzero_id() {
        let mut first = ActivationContextStack::empty();
        let mut second = ActivationContextStack::empty();
        first.attach();
        second.attach();
        assert_ne!(first.stack_id, 0);
        assert_ne!(second.stack_id, 0);
        assert_ne!(first.stack_id, second.stack_id);
    }

    /// The word a context carries stays the stack's address when the owning
    /// box moves, since the heap cell does not.
    #[test]
    fn test_attach_word_survives_moving_the_owning_box() {
        let mut boxed = Box::new(ActivationContextStack::empty());
        let word = boxed.attach();
        let moved = boxed;
        let head = core::ptr::addr_of!(moved.frame_list_cache) as usize;
        assert_eq!(word, core::ptr::addr_of!(*moved) as usize);
        assert_eq!(moved.frame_list_cache, ListEntry::empty_at(head));
    }

    /// Attaching a stack that has been used would overwrite its cache list.
    #[cfg(debug_assertions)]
    #[test]
    #[should_panic(expected = "attach runs once")]
    fn test_attach_twice_is_refused() {
        let mut stack = ActivationContextStack::empty();
        stack.attach();
        stack.attach();
    }

    /// A stack nothing was pushed on — the shape of every task that never
    /// touches an activation context — must be answered without reaching the
    /// loader or the heap.
    #[test]
    fn test_release_of_an_untouched_stack_reports_nothing_to_do() {
        let mut stack = ActivationContextStack::empty();
        assert_eq!(
            stack.release(),
            Release::Empty,
            "an unattached stack named frames"
        );
        stack.attach();
        assert_eq!(
            stack.release(),
            Release::Empty,
            "an attached, unused stack named frames"
        );
        assert!(!stack.has_frames());
    }
}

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
//! loader's deallocation routine never runs over it. The counters are seeded
//! the way the loader seeds its own: cookie sequence from one, and a stack id
//! that is non-zero and distinct per stack. A task cancelled between an
//! activation and its deactivation leaves frames and the reference counts they
//! hold behind, and frame-list blocks the loader cached on the stack are not
//! freed at teardown. Both are a leak confined to that task and never a stale
//! pointer, since the block that owns the stack outlives every switch that
//! exposes it.

use core::sync::atomic::{AtomicU32, Ordering};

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
    reason = "the OS loader reads these fields, Rust never does"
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
}

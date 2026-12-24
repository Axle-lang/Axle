//! Whether an allocation outlives the scope that made it.

use serde::{Deserialize, Serialize};

/// Whether the value this site allocates outlives the scope that made it.
///
/// The fact rides on the allocation node, like [`crate::verdict::memory::CtorDisposition`] beside
/// it and for the same reason: a cloned or inlined subtree carries its own
/// answer, where a program-level set keyed on node ids loses one the moment a
/// pass renumbers what it copies.
///
/// # Why it is a stamp and not a rewrite
///
/// The rewrite — turning a confined `HeapAlloc` into a `StackAlloc` — is an
/// **optimisation**, and skipping it must leave a correct program. Reading the
/// rewrite *as* the fact makes that impossible: a surviving `HeapAlloc` then
/// means "escaped" only when the promotion ran, and means nothing when it did
/// not. Neither reading is safe to guess. Registering a scope-exit release for
/// every survivor double-frees the escaping ones, and registering none leaks
/// the confined ones — the two wrongs of one missing fact.
///
/// So the analysis stamps here and the promotion reads it. `drop_insertion`
/// reads it too, and gets the same answer at every optimisation level.
///
/// # Which way "conservative" runs
///
/// [`AllocEscape::Unproven`] is the default and means *nothing has answered*.
/// It is not a synonym for either verdict, and a consumer that treats it as one
/// picks one of the two wrongs above. The mandatory analysis leaves none behind;
/// a node still carrying it is a schedule that ran wrong, which is what
/// `drop_insertion` reports rather than absorbs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum AllocEscape {
    /// Nothing has answered for this site.
    #[default]
    Unproven,
    /// A reference to the value survives the scope that allocated it — it is
    /// returned, thrown, stored into an outliving place, spawned, or bound
    /// somewhere the frame does not reclaim. Its release belongs to whoever it
    /// escaped to.
    Escapes,
    /// The value dies with the scope that allocated it. Nothing outside can
    /// reach it, so this scope owes its release — and, when the promotion runs,
    /// it need not be on the heap at all.
    Confined,
    /// The value dies with its frame, so the frame owes its release, but a
    /// frame slot cannot hold it: a later iteration or a later value of the
    /// local that holds it still reads it after a stack promotion would have
    /// reused that storage, the object runs a destructor at an overwrite the
    /// slot's single teardown cannot honour, or an awaited call's coroutine
    /// frame reads it through its address while its caller keeps it.
    ///
    /// Told apart from [`Self::Escapes`] because the two answer the release
    /// question oppositely: an escaping value is released by whoever it escaped
    /// to, this one by nobody but its frame. Read as `Escapes`, every such
    /// object leaked.
    OutlivesItsSlot,
    /// A reference to the value survives the scope that allocated it only
    /// because tasks were launched on it, and the frame awaits every one of
    /// them on every path to its exits: the frame owes the release, after the
    /// awaits.
    ///
    /// Told apart from [`Self::Escapes`] because the release question has the
    /// opposite answer, and from [`Self::OutlivesItsSlot`] because the value
    /// is still reachable from another thread until the awaits, so it is never
    /// a frame slot and a monitor on it is never private. The release is owed
    /// at the frame's normal exits only: a path that leaves by raising may
    /// leave a task running, and freeing under it is the use-after-free the
    /// escape guarded against.
    EscapesToJoinedTasks,
    /// The value dies with its frame, so the frame owes its release, and it
    /// shares a name or a choice with an object made elsewhere: handed over by
    /// a callee, or lent by its owner. One release serves whichever is there,
    /// and it is the heap's, so this one stays on the heap.
    SharesAHeapSlot,
}

impl AllocEscape {
    /// `true` when whoever the value escaped to releases it, so the frame files
    /// no release of its own.
    pub fn is_released_by_its_new_owner(self) -> bool {
        match self {
            AllocEscape::Escapes => true,
            AllocEscape::Unproven
            | AllocEscape::Confined
            | AllocEscape::OutlivesItsSlot
            | AllocEscape::SharesAHeapSlot
            | AllocEscape::EscapesToJoinedTasks => false,
        }
    }

    /// `true` when no thread but the frame's own can reach the value: the only
    /// verdict under which a monitor on it excludes nobody.
    pub fn is_private_to_its_frame(self) -> bool {
        match self {
            AllocEscape::Confined => true,
            AllocEscape::Unproven
            | AllocEscape::Escapes
            | AllocEscape::OutlivesItsSlot
            | AllocEscape::SharesAHeapSlot
            | AllocEscape::EscapesToJoinedTasks => false,
        }
    }

    /// `true` when the value may live in a frame slot: it dies with its scope
    /// and nothing reads it after the slot is reused.
    pub fn is_stack_promotable(self) -> bool {
        match self {
            AllocEscape::Confined => true,
            AllocEscape::Unproven
            | AllocEscape::Escapes
            | AllocEscape::OutlivesItsSlot
            | AllocEscape::SharesAHeapSlot
            | AllocEscape::EscapesToJoinedTasks => false,
        }
    }

    /// `true` when nothing has answered for this site — a schedule fault, never
    /// a verdict.
    pub fn is_unproven(self) -> bool {
        matches!(self, AllocEscape::Unproven)
    }
}

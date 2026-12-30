//! Who releases the block a constructor abandons by raising, and why a release
//! is declared withheld.

/// Who releases the block a constructor abandons by raising.
///
/// Its own type rather than a variant of the owner of a normal release: the raising path
/// never refuses and never names a flag or a join, and the normal path never
/// answers with the allocation's own release of an unbuilt object.
#[must_use]
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum UnwindOwner<F> {
    /// The allocation releases its own block, the object being unbuilt and
    /// nothing else naming it. Before that, the constructor releases each of
    /// `fields` it had written on every path to the raise: the block carries no
    /// record of which fields were written, so a field is released only at a
    /// raise its store dominates.
    Allocation {
        /// The fields the constructor owes a release on the raising path.
        fields: Vec<F>,
    },
    /// Declared to be left unreleased, never silently: neither the block nor
    /// any field.
    Leaked {
        /// Why nothing is released.
        reason: LeakReason,
    },
}

/// Why a declared leak is not released.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum LeakReason {
    /// The constructor parks its receiver, so freeing the abandoned block would
    /// free storage something else now holds.
    ReceiverParked,
    /// The constructor could not be read, so nothing proves the block is free to
    /// release.
    ReceiverUnread,
    /// The value sits in a trait-typed slot whose declarers are open.
    OpenTraitSlot,
    /// No escape verdict reached the site, so nothing proves who owns it: the
    /// walk takes the leak rather than guess.
    EscapeUnproven,
    /// A native routine owns the storage.
    NativeOwned,
    /// A handle was dropped without its closing call.
    HandleAbandoned,
    /// A second holder may name the value a store displaces, so releasing it
    /// at the store would free storage that holder still reads.
    DisplacedValueShared,
    /// The store has no place for the release of the value it displaces: the
    /// place cannot be read twice without effect, the store is a block's value,
    /// or it sits where whether an earlier store ran is not known.
    DisplacedStoreUnplaced,
    /// A raising constructor wrote the field somewhere other than the
    /// statement list of its own body, so whether the store ran before a given
    /// raise is not known.
    FieldWrittenOffSpine,
    /// The reclaim that examined the store proved no release of the value it
    /// displaces: the target is not proven its sole owner, the new value may
    /// be that value, or the reclaim has no release for its kind. Leaving it
    /// costs a leak where a guess could cost a double free.
    DisplacedOwnerUnproven,
    /// The value is written into a name under a branch or a loop, where a
    /// release at the name's exit would also run on the paths that skipped
    /// the store, over a value the name does not own there.
    StoredOffTheDeclaringBlock,
    /// An array buffer built where it is read — lent to a call that does not
    /// keep it, or read for one value — that no name holds: there is nothing
    /// to file its release against.
    UnnamedTemporary,
    /// The field is proven solely held and released by its type, but its
    /// holder has no destructor to run that release: the value it holds last
    /// is never freed.
    HolderWithoutDestructor,
    /// A task borrows the value and nothing proves the frame waits for it
    /// before its exit, so releasing the value there could free what the task
    /// still reads.
    LentToAnUnjoinedTask,
    /// Something else holds a part of the value (`let p = [h.node];`), and it may be
    /// read after the frame: releasing the value would release that part with it.
    PartHeldElsewhere,
}

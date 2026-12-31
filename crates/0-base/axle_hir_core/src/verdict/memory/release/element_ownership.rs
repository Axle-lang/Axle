//! The evidence a per-slot release requires: one answer per element kind whose
//! release could double-free.
//!
//! Entry: a caller's proof, or its absence. Exit: the value
//! [`crate::verdict::memory::ArrayElementCleanup::classify`] reads before it names a release.
//! Nothing here proves anything — each caller states what it holds, and the
//! default states nothing.

/// Whether an array's slots of one element kind are the array's own to
/// release, or somebody else's to keep.
///
/// A two-variant enum rather than a bare positional `bool` (CONV-015): the
/// call site reads [`SlotOwnership::Borrowed`], not `false`, and the two
/// spellings of the answer cannot be swapped by accident.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SlotOwnership {
    /// The array is the only owner of these slots — release each live one at
    /// teardown.
    Owned,
    /// Somebody else owns them. Leave them alone; the array frees its buffer
    /// and abandons the payloads.
    #[default]
    Borrowed,
}

/// The evidence [`crate::verdict::memory::ArrayElementCleanup::classify`] requires, one answer
/// per element kind whose release could double-free.
///
/// The answers travel together through every caller, so they are a named
/// struct rather than positionals of one type — which is also the shape that
/// makes a swap impossible to write (CONV-014).
///
/// The questions have **different evidence** and must not be collapsed into
/// one flag. A collection's backing `string[]` field is stamped element-owning
/// at generic instantiation; a local `T[]` of an owned class or of buffers is
/// proven element-owning by walking the function that declares it. A caller
/// holding one proof and not another says so.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ElementOwnership {
    /// Whether this array's `string` slots are its own to `axle_string_free`.
    pub strings: SlotOwnership,
    /// Whether this array's owned-class slots are its own to destruct and
    /// free.
    pub objects: SlotOwnership,
    /// Whether this array's dynamic-array slots (`T[][]`) are its own to
    /// free.
    ///
    /// A face of its own rather than a reading of `objects`: an aggregate that
    /// owns its objects outright — a class field, an enum payload — says
    /// nothing about the inner buffers of a `T[][]`, which its author may free
    /// by hand in a `drop()` that no slot store clears.
    pub buffers: SlotOwnership,
    /// Whether this array's `Future<T>` slots are its own to give up.
    ///
    /// Said by the proof over a binding and by nothing else: a handle is a number, so
    /// the aggregate that holds the array cannot tell who else may await the task.
    pub tasks: SlotOwnership,
}

impl ElementOwnership {
    /// No kind is proven — the array releases its buffer and nothing else.
    /// The answer a caller gives when it has no proof to offer, and the
    /// [`Default`].
    pub fn borrowed() -> Self {
        Self::default()
    }

    /// One answer for every kind of slot: what a proof about the binding or the
    /// function an array comes from says of all of them.
    pub fn of_every_slot(slots: SlotOwnership) -> Self {
        Self {
            strings: slots,
            objects: slots,
            buffers: slots,
            tasks: slots,
        }
    }

    /// The array solely owns its owned-class slots; its `string` slots are
    /// still somebody else's.
    ///
    /// The asymmetry is not an oversight. A container's `string[]` earns its
    /// element walk from a stamp `hir_builder` writes at instantiation, and no
    /// caller of this constructor holds that stamp; every one of them is
    /// instead speaking for an aggregate that owns its objects outright — a
    /// class field released by that class's destructor, an enum payload
    /// released with its variant, or the zeroing decision, which must assume
    /// the widest walk any later caller could ask for.
    ///
    /// None of them speaks for the inner buffers of a `T[][]` nor for the tasks of a
    /// `Future<T>[]`, so [`Self::buffers`] and [`Self::tasks`] stay borrowed.
    pub fn owns_objects() -> Self {
        Self {
            strings: SlotOwnership::Borrowed,
            objects: SlotOwnership::Owned,
            buffers: SlotOwnership::Borrowed,
            tasks: SlotOwnership::Borrowed,
        }
    }
}

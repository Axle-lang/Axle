//! The part a compiler-minted local plays, when it is not an author's binding.

/// The part a compiler-minted local plays, when it is not an author's binding.
///
/// A property of the binding rather than a convention of its spelling: a proof
/// that needs to tell the minted copy from a user's `let` reads this, and a
/// user's identifier can never collide with it.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum LocalRole {
    /// A binding the author wrote, or any minted local no proof treats apart.
    #[default]
    Binding,
    /// The copy a synthesised destructor binds to the value of an enum field so
    /// the tag-keyed payload release has a local to read. That copy is the
    /// field's release, not a second holder of the payload.
    FieldReleaseCopy,
    /// A drop flag every set of which marks the guarded value leaving its names
    /// at the statement that follows: a move into a callee, a `drop`. A cleared
    /// flag means the names still hold the value; a set one, that none does.
    DepartureFlag,
    /// Any other drop flag: some set says a name holds a value it does not own,
    /// or is written ahead of the statement the value leaves at.
    DropFlag,
    /// The index a `for (v of arr)` desugar walks the array with. Its loop's
    /// end is the length of the array the element read follows, so the end is
    /// read with that array at each test and never fixed at entry: a body that
    /// rebinds the array would otherwise run the element read past its end.
    ArrayWalkIndex,
    /// The array a `for (v of <computed array>)` desugar evaluates once. No source can
    /// name it: the loop reads its length and its slots, and nothing stores through it.
    WalkedArray,
    /// The binding an `own` parameter is read through when the body hands it
    /// on along some paths only, each time through a door a drop flag can
    /// mark. It is written before `drop_insertion` plans its flags, so the
    /// plan reads the storage the caller transferred as owned storage this
    /// binding releases, and flags it as it flags any other local.
    TransferredParam,
    /// The object an argument of a launch is read out of, when the source gave it
    /// no name. The author cannot be told to await the task for it, so a task that
    /// may outlive the frame keeps it, and it is released by nobody.
    LaunchedOwner,
}

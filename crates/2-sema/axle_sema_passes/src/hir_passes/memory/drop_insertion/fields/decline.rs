//! Why the value a field store displaces is left alone.
//!
//! Entry: the clause of `field_store` that refused a release. Exit: the reason,
//! as the ledger withholds it; the decision table reads it as a declared leak
//! through `decision::facts::DisplacedLeft::of_field`.

/// Why the value a store displaces is left alone. Every arm but
/// [`Self::FirstStore`] leaks it on purpose, and says which purpose.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(in super::super) enum Decline {
    /// Whole-program eligibility refused the field: aliased out somewhere, a
    /// store that does not move a unique owner in, or a refcounted slot.
    NotEligible,
    /// A struct literal carries another name's value in this field, and that name
    /// releases it. Nothing at the store says whether it still sits there, or a
    /// local goes on reading what does.
    Carried,
    /// A local reads the old object, and a part of that object was given to an owner,
    /// often to this very field: `self.head = first.next;`.
    PartGivenAway,
    /// Re-reading the receiver is not free of effect, so the release cannot
    /// address the object the store does without evaluating it twice.
    ImpureReceiver,
    /// The store is the value of a block, so nothing can be placed after it:
    /// the release that follows a store has no position to run at.
    BlockValue,
    /// Nothing is displaced: the slot holds what `zero_init` left.
    FirstStore,
    /// A constructor store inside a branch or a nested block, where whether an
    /// earlier store ran is not known.
    NotStraightLine,
    /// A constructor store whose receiver is neither `self` nor a parameter: it
    /// may name the object being built, whose fields the `stored` set follows
    /// through `self` alone.
    NotSelfReceiver,
    /// A constructor's first top-level store into a field something else may
    /// already have written: a store in a branch, or for a field a base class
    /// declares, a `super(..)` not known to have completed. Whether a value is
    /// displaced is not known.
    EarlierWriteUnplaced,
}

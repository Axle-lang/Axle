//! [`Pending`] — the entries of a LIFO stack above a [`Floor`], released
//! top-down.
//!
//! A back end keeps several stacks of things an abrupt exit owes: a lock to
//! unlock, a buffer to free, a `finally` body to run. Each exit leaves only the
//! constructs registered *after* the target scope was entered, so it releases
//! the entries above a depth snapshot and spares the ones below. Written by hand
//! per stack, the arithmetic — "nothing when the stack is not above the floor",
//! "innermost first", "stop once the block ends" — is re-derived at every
//! stack, and one copy that reads the order the wrong way round is a lock
//! released out of order with nothing red.
//!
//! The walk is split from the stack on purpose. Releasing an entry needs the
//! caller's whole context mutably, and that context owns the stack, so the
//! entries are lifted out first ([`Pending::above`] copies them,
//! [`Pending::detach_above`] removes them) and released against the context
//! afterwards ([`Pending::run_top_down`]). A *detached* entry is gone from the
//! stack while it runs, so an exit emitted from inside it sees only the entries
//! below the floor: the re-entrancy bound a `finally` that itself returns
//! needs. [`Pending::reattach`] puts them back.
//!
//! R-09: entries and the context are the caller's own types; nothing here names
//! an LLVM or a source-language concept.

/// A depth snapshot of a stack: the number of entries below the line an unwind
/// must not cross.
///
/// An entry is *above* the floor when it was pushed after the snapshot was
/// taken. A floor at or past the stack's length has nothing above it, which is
/// an empty answer rather than a refusal the caller must handle.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Default)]
pub struct Floor {
    /// How many entries sit below the line.
    pub depth: usize,
}

impl Floor {
    /// The line under every entry: an unwind against it releases the whole
    /// stack.
    pub const BOTTOM: Self = Self { depth: 0 };
}

/// What ends a [`Pending::run_top_down`] before its entries do.
pub enum Termination<C> {
    /// Release every entry, whatever the context looks like after each one.
    Ignore,
    /// Release none once the predicate holds, checked before each entry
    /// including the first: an entry that ended the block supersedes the ones
    /// still waiting, whose emission after a terminator would be refused.
    StopWhen(fn(&C) -> bool),
}

impl<C> Termination<C> {
    fn has_ended(&self, context: &C) -> bool {
        match self {
            Self::Ignore => false,
            Self::StopWhen(ended) => ended(context),
        }
    }
}

/// The entries of one stack that lie above a [`Floor`], oldest first, waiting
/// to be released.
#[must_use = "entries lifted off a stack are released by `run_top_down`, and a \
              detached set is owed back through `reattach`"]
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pending<T> {
    entries: Vec<T>,
}

impl<T> Pending<T> {
    /// The entries above `floor` of a stack read bottom-up, taken by value and
    /// leaving the stack as it was.
    ///
    /// A stack made of frames reads as one: flatten it into `entries`, and the
    /// floor counts entries rather than frames.
    pub fn above(entries: impl IntoIterator<Item = T>, floor: Floor) -> Self {
        Self {
            entries: entries.into_iter().skip(floor.depth).collect(),
        }
    }

    /// Remove the entries above `floor` from `stack` and hand them back.
    ///
    /// While they are detached, anything released from inside them reaches only
    /// what lies below the floor. Owed back through [`Self::reattach`].
    pub fn detach_above(stack: &mut Vec<T>, floor: Floor) -> Self {
        if stack.len() <= floor.depth {
            return Self {
                entries: Vec::new(),
            };
        }
        Self {
            entries: stack.split_off(floor.depth),
        }
    }

    /// Put the entries back on top of `stack`, in the order they were detached.
    pub fn reattach(self, stack: &mut Vec<T>) {
        stack.extend(self.entries);
    }

    /// How many entries are waiting.
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// `true` when nothing lies above the floor.
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Release every entry, newest first, through `release`.
    ///
    /// The first error ends the walk and is returned; the entries after it are
    /// not released. `termination` decides whether the walk also ends early
    /// once the context says so.
    pub fn run_top_down<C, E>(
        &self,
        context: &mut C,
        termination: Termination<C>,
        mut release: impl FnMut(&mut C, &T) -> Result<(), E>,
    ) -> Result<(), E> {
        for entry in self.entries.iter().rev() {
            if termination.has_ended(context) {
                break;
            }
            release(context, entry)?;
        }
        Ok(())
    }
}

//! Whether a `Shared<T>` count is adjusted with an atomic operation.

use std::collections::HashSet;

use crate::ids::TypeId;

/// Emission shape for a `Shared<T>` strong-count increment/decrement.
/// Stamped by sema's `hir_analyses::thread_locality` on
/// `HirExprKind::RefcountInc` / `RefcountDec` and on an
/// [`crate::ArrayElementCleanup::RefcountDec`] slot cleanup; codegen's
/// `alloc::refcount` emitters read the field instead of re-deriving the
/// class's thread-locality (CONV-001).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
pub enum RefcountAtomicity {
    /// Default — codegen emits `atomicrmw` (increment) / `atomicrmw` +
    /// last-drop `fence(Acquire)` (decrement). Correct for every class
    /// until `thread_locality` proves otherwise.
    #[default]
    Atomic,
    /// Sema proved this class's `Shared<T>` handle never crosses a
    /// `spawn` boundary — codegen emits a plain `load` + `add`/`sub` +
    /// `store`, and the decrement's last-drop edge skips the fence (no
    /// other thread can ever observe or race the count).
    Plain,
}

impl RefcountAtomicity {
    /// The discipline of a count on an instance of `class`, given the classes
    /// proven never to reach another thread: `Plain` for one of them, `Atomic`
    /// for any other and for a referent whose class is not known.
    ///
    /// The one statement of the rule. The pass that proves the set stamps each
    /// refcount node through it, and a site with no node to carry the stamp
    /// asks it with the same set, so the two cannot answer differently for one
    /// class.
    pub fn of_class(class: Option<TypeId>, thread_confined: &HashSet<TypeId>) -> Self {
        match class {
            Some(id) if thread_confined.contains(&id) => RefcountAtomicity::Plain,
            Some(_) | None => RefcountAtomicity::Atomic,
        }
    }

    /// `true` for the [`Self::Plain`] (non-atomic) witness.
    pub fn is_plain(self) -> bool {
        matches!(self, RefcountAtomicity::Plain)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A count is plain only for a class proven confined to one thread. An
    /// unknown class and a class outside the set both keep the atomic
    /// operation: a count wrongly plain races.
    #[test]
    fn test_refcount_atomicity_of_class_is_plain_only_for_a_confined_class() {
        let confined = TypeId::new(3);
        let shared = TypeId::new(4);
        let thread_confined = HashSet::from([confined]);

        assert_eq!(
            RefcountAtomicity::of_class(Some(confined), &thread_confined),
            RefcountAtomicity::Plain
        );
        assert_eq!(
            RefcountAtomicity::of_class(Some(shared), &thread_confined),
            RefcountAtomicity::Atomic
        );
        assert_eq!(
            RefcountAtomicity::of_class(None, &thread_confined),
            RefcountAtomicity::Atomic
        );
    }

    // The refcount-atomicity stamp defaults to `Atomic`: an unstamped
    // `RefcountInc`/`RefcountDec` must keep codegen emitting `atomicrmw` + the
    // last-drop fence. A flipped default would drop the ordering guarantee for
    // every class until `thread_locality` proves it safe.
    #[test]
    fn test_refcount_atomicity_defaults_to_atomic() {
        assert_eq!(RefcountAtomicity::default(), RefcountAtomicity::Atomic);
        assert!(!RefcountAtomicity::default().is_plain());
    }

    #[test]
    fn test_refcount_atomicity_plain_is_plain() {
        assert!(RefcountAtomicity::Plain.is_plain());
        assert_ne!(RefcountAtomicity::Atomic, RefcountAtomicity::Plain);
    }
}

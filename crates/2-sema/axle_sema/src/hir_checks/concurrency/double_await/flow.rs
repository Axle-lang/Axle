//! The state the double-consumption walk carries along one path: which
//! handles every path reaching a point has drained, and which bindings hold a
//! copy of another binding's handle.
//!
//! `None` in place of a [`Flow`] is a point no path reaches — after a
//! `return`, a `throw`, a `break`. It is the identity of [`meet`]: a branch
//! that leaves contributes nothing to the join after it.

use std::collections::{HashMap, HashSet};

use axle_hir::{LocalId, ParamId};

/// A binding that names a handle, or an array of handles.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(super) enum Binding {
    Local(LocalId),
    Param(ParamId),
}

/// What a consuming verb drains, as the walk can name it.
#[derive(Debug, Clone, Copy)]
pub(super) enum Target {
    /// The handle a binding holds.
    Handle(Binding),
    /// One element of an array binding, at a constant index.
    Element(Binding, i128),
    /// One element at an index known only at run time.
    SomeElement(Binding),
    /// Every element of an array binding — `await all fs`.
    EveryElement(Binding),
}

impl Target {
    /// The binding the source names, for the diagnostic.
    pub(super) fn binding(self) -> Binding {
        match self {
            Target::Handle(b)
            | Target::Element(b, _)
            | Target::SomeElement(b)
            | Target::EveryElement(b) => b,
        }
    }
}

/// A drained slot, keyed on the binding that owns the handle.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Slot {
    /// The binding's handle — for an array binding, every element.
    Whole(Binding),
    /// One element of an array binding.
    Element(Binding, i128),
}

impl Slot {
    fn binding(self) -> Binding {
        match self {
            Slot::Whole(b) | Slot::Element(b, _) => b,
        }
    }

    fn moved_to(self, heir: Binding) -> Slot {
        match self {
            Slot::Whole(_) => Slot::Whole(heir),
            Slot::Element(_, i) => Slot::Element(heir, i),
        }
    }
}

/// The handles drained on every path reaching a point, and the copies.
#[derive(Debug, Clone, Default)]
pub(super) struct Flow {
    drained: HashSet<Slot>,
    /// A binding that holds a copy of another's handle, mapped to the binding
    /// that owns it — always an owner, never another copy, so one hop ends it.
    copies: HashMap<Binding, Binding>,
    /// The bindings minted from a launch a caller marked, and not read since
    /// on **some** path reaching here. The opposite polarity to `drained`:
    /// a join keeps what either arm still owes, because one path that never
    /// touches the handle again is enough for the handle to be abandoned.
    pending: HashSet<Binding>,
}

impl Flow {
    /// `b` holds a marked handle nothing has read yet.
    pub(super) fn mint_pending(&mut self, b: Binding) {
        self.pending.insert(b);
    }

    /// `b` is read, or overwritten by a value that is not a marked handle:
    /// either way it owes no reading.
    pub(super) fn settle_pending(&mut self, b: Binding) {
        self.pending.remove(&b);
    }

    /// Owe no reading from here on. A `catch` starts from a point the `try`
    /// body may have left after reading any handle it names, so none is known
    /// to be unread there.
    pub(super) fn forget_pending(&mut self) {
        self.pending.clear();
    }

    /// The bindings holding a marked handle that some path reaching here never
    /// read.
    pub(super) fn pending(&self) -> impl Iterator<Item = Binding> + '_ {
        self.pending.iter().copied()
    }

    fn owner(&self, b: Binding) -> Binding {
        self.copies.get(&b).copied().unwrap_or(b)
    }

    /// Drain `target`; `true` when every path reaching here had drained it.
    pub(super) fn drain(&mut self, target: Target) -> bool {
        let owner = self.owner(target.binding());
        let whole = Slot::Whole(owner);
        match target {
            Target::Handle(_) => !self.drained.insert(whole),
            Target::Element(_, i) => {
                let element_again = !self.drained.insert(Slot::Element(owner, i));
                self.drained.contains(&whole) || element_again
            }
            // Undecidable which element: refused only when all are gone.
            Target::SomeElement(_) => self.drained.contains(&whole),
            Target::EveryElement(_) => {
                let any_before = self.drained.iter().any(|s| s.binding() == owner);
                self.drained.insert(whole);
                any_before
            }
        }
    }

    /// `true` when the handle `b` held at entry is drained here.
    pub(super) fn has_drained(&self, b: Binding) -> bool {
        self.drained.contains(&Slot::Whole(self.owner(b)))
    }

    /// `b` is written a fresh value — a copy of `copy_of`'s handle, or a new
    /// one. Its old handle lives on in the bindings that copied it: the first
    /// of them becomes the owner and inherits what was drained of it.
    pub(super) fn rebind(&mut self, b: Binding, copy_of: Option<Binding>) {
        if self.copies.remove(&b).is_none() {
            // Every copy holds the same handle, so which one inherits it does
            // not change a verdict.
            let heirs: Vec<Binding> = self
                .copies
                .iter()
                .filter(|(_, owner)| **owner == b)
                .map(|(copy, _)| *copy)
                .collect();
            if let Some((heir, rest)) = heirs.split_first() {
                self.copies.remove(heir);
                for other in rest {
                    self.copies.insert(*other, *heir);
                }
                let inherited: Vec<Slot> = self
                    .drained
                    .iter()
                    .filter(|s| s.binding() == b)
                    .map(|s| s.moved_to(*heir))
                    .collect();
                self.drained.extend(inherited);
            }
            self.drained.retain(|s| s.binding() != b);
        }
        if let Some(source) = copy_of {
            let owner = self.owner(source);
            if owner != b {
                self.copies.insert(b, owner);
            }
        }
    }

    /// An element of the array `b` is written: `at` names it when the index
    /// is a constant. What remains drained of the other elements is no longer
    /// known as a whole, so the whole-array mark goes too.
    pub(super) fn refill(&mut self, b: Binding, at: Option<i128>) {
        let owner = self.owner(b);
        self.drained.retain(|s| match (*s, at) {
            (Slot::Whole(o), _) => o != owner,
            (Slot::Element(o, i), Some(written)) => o != owner || i != written,
            (Slot::Element(o, _), None) => o != owner,
        });
    }
}

/// The state after two paths join: what both drained, the copies both agree
/// on. An unreached path (`None`) contributes nothing.
pub(super) fn meet(a: Option<Flow>, b: Option<Flow>) -> Option<Flow> {
    match (a, b) {
        (None, other) | (other, None) => other,
        (Some(a), Some(b)) => Some(Flow {
            drained: a.drained.intersection(&b.drained).copied().collect(),
            copies: a
                .copies
                .into_iter()
                .filter(|(copy, owner)| b.copies.get(copy) == Some(owner))
                .collect(),
            pending: a.pending.union(&b.pending).copied().collect(),
        }),
    }
}

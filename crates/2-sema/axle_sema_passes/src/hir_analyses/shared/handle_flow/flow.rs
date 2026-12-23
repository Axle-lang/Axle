//! The state the double-consumption walk carries along one path: which
//! handles every path reaching a point has drained, which bindings hold a
//! copy of another binding's handle, and which launch-minted handles every
//! path has left unread.
//!
//! `None` in place of a [`Flow`] is a point no path reaches — after a
//! `return`, a `throw`, a `break`. It is the identity of [`meet`]: a branch
//! that leaves contributes nothing to the join after it.

use std::collections::{HashMap, HashSet};

use axle_hir_core::ids::{LocalId, ParamId};

use super::Unread;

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
    /// Every element of an array binding — `Future::all(fs)`.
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
    ///
    /// This is the refusal's polarity ([`Unread::SomePath`]); the release reads
    /// the dual [`Self::must_unread`].
    pending: HashSet<Binding>,
    /// The bindings minted from a launch a caller marked that **every** path
    /// reaching here left unread — the must-polarity dual of `pending`, joined
    /// by **intersection over the arms that minted the binding**, so a handle
    /// read on one arm of a branch is not reported as unread, while one minted
    /// inside a single arm stays unread at the join.
    ///
    /// An entry is the handle's **owner**, never a copy: a copy names the same
    /// one-shot handle, so a reading through any name settles the whole alias
    /// set, and a reservation stands as long as one name still holds it. A copy
    /// is a hand-over, not a consumption — see [`Self::rebind`] and
    /// [`Self::revive_release`].
    ///
    /// The release reads this rather than `pending` because a
    /// `CancelFutureHandle` is emitted once at a scope exit every reaching path
    /// shares: naming a handle one path read would release a row that path's
    /// owner still holds. `pending`'s some-path answer is right for E0769, whose
    /// refusal fires when a single path abandons a borrow.
    must_unread: HashSet<Binding>,
    /// The bindings minted on some path reaching here, read or not. Lets a join
    /// tell an arm that read a handle from an arm the handle's scope never
    /// entered: only the first one disqualifies it from `must_unread`.
    minted: HashSet<Binding>,
}

impl Flow {
    /// `b` holds a marked handle nothing has read on this path yet: unread
    /// under both polarities — it is one path, so "some path" and "every path"
    /// agree here.
    pub(super) fn mint(&mut self, b: Binding) {
        let owner = self.owner(b);
        self.pending.insert(b);
        self.must_unread.insert(owner);
        self.minted.insert(b);
    }

    /// `b` is read: a handle it holds that was waiting on a reading is settled
    /// under **every** name of it. The bindings are aliases of one one-shot
    /// handle, so a reading of any of them leaves the handle with an owner
    /// that can drain it, and the release must not name it anymore — a cancel
    /// under a surviving name is a double release.
    pub(super) fn settle(&mut self, b: Binding) {
        self.pending.remove(&b);
        let owner = self.owner(b);
        self.must_unread.remove(&owner);
    }

    /// The handle `b` names is still owed a release: every name of it so far
    /// left it unread.
    pub(super) fn owes_release(&self, b: Binding) -> bool {
        let owner = self.owner(b);
        self.must_unread.contains(&owner)
    }

    /// A copy's source read hands the handle to a second name, it does not
    /// consume it: the reservation the read settled under
    /// [`Self::settle`] stands again under the handle's owner, which is what
    /// keeps `let h = g;` with neither name read releasable.
    pub(super) fn revive_release(&mut self, b: Binding) {
        let owner = self.owner(b);
        self.must_unread.insert(owner);
    }

    /// Owe no reading from here on, under either polarity. A `catch` starts from
    /// a point the `try` body may have left after reading any handle it names,
    /// so none is known to be unread there — and `must_unread` is cleared too:
    /// the path that threw may have read a handle before it, so the release must
    /// not name one the catch's handler still owes.
    pub(super) fn forget_unread(&mut self) {
        self.pending.clear();
        self.must_unread.clear();
    }

    /// The bindings holding a marked handle left unread under `polarity` — on
    /// some path, or on every path. See [`Unread`].
    pub(super) fn unread(&self, polarity: Unread) -> impl Iterator<Item = Binding> + '_ {
        match polarity {
            Unread::SomePath => self.pending.iter(),
            Unread::EveryPath => self.must_unread.iter(),
        }
        .copied()
    }

    /// `true` unless this path minted `b` and then read it.
    pub(super) fn unread_or_unminted(&self, b: Binding) -> bool {
        self.must_unread.contains(&b) || !self.minted.contains(&b)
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
    ///
    /// The release reservation does **not** move to a copy: a copy's block may
    /// be shorter-lived than the name being overwritten, and a cancel emitted
    /// at the copy's exit would free a row a surviving name still holds. The
    /// reservation `b` carried is dropped with the old handle, which is left to
    /// its other names — the direction that leaks, never one that frees twice.
    ///
    /// A copy (`copy_of` a bare binding) adds `b` as another name of the
    /// source's handle; it does **not** settle the source. A declaration's
    /// caller re-arms the reservation through [`Self::revive_release`], because
    /// the source's read during the copy settled it.
    pub(super) fn rebind(&mut self, b: Binding, copy_of: Option<Binding>) {
        let was_copy = self.copies.remove(&b).is_some();
        self.must_unread.remove(&b);
        self.pending.remove(&b);
        if !was_copy {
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
        (Some(a), Some(b)) => {
            let must_unread = a
                .must_unread
                .iter()
                .chain(&b.must_unread)
                .filter(|x| a.unread_or_unminted(**x) && b.unread_or_unminted(**x))
                .copied()
                .collect();
            Some(Flow {
                drained: a.drained.intersection(&b.drained).copied().collect(),
                copies: a
                    .copies
                    .into_iter()
                    .filter(|(copy, owner)| b.copies.get(copy) == Some(owner))
                    .collect(),
                pending: a.pending.union(&b.pending).copied().collect(),
                must_unread,
                minted: a.minted.union(&b.minted).copied().collect(),
            })
        }
    }
}

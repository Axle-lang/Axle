//! Whether a drop flag can serve one owner set, and which clause says no.
//!
//! Entry: the scan's notes and a set with the members that part from it. Exit:
//! the set is served, or refused with the first clause it fails.

use std::collections::HashSet;

use axle_hir_core::ids::LocalId;

use super::{Departures, Scan};
use crate::hir_passes::memory::drop_insertion::bindings::flag_candidates::joins::CopyStore;
use crate::hir_passes::memory::drop_insertion::bindings::owner_set::OwnerSet;

/// The clause that keeps a set of names from a drop flag.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(in crate::hir_passes::memory::drop_insertion) enum FlagRefusal {
    /// The owner is no `let` of this body.
    OwnerUndeclared,
    /// Every path of the declaring block does the same, so no flag is needed.
    NothingConditional,
    /// A member is declared outside the owner's block, where the flag is not.
    MemberOutOfSight,
    /// A statement both moves and stores a member, or a store copies a name.
    Entangled,
    /// A store displaces a value the name of a choice may still read.
    StoredUnderAChoice,
    /// A store sits inside a larger expression.
    StoreInsideExpression,
    /// A member leaves by a door the walk does not mark.
    UnmarkedDoor,
    /// A store into a shared value runs on some paths only.
    StoreCannotSplit,
    /// A join meets a `drop` written by hand.
    DropMeetsJoin,
}

impl FlagRefusal {
    /// The clause in words, for the journal.
    pub(in crate::hir_passes::memory::drop_insertion) fn explain(self) -> &'static str {
        match self {
            FlagRefusal::OwnerUndeclared => "it is declared by no `let` of the body",
            FlagRefusal::NothingConditional => "no path hands it on alone",
            FlagRefusal::MemberOutOfSight => "a name of its value is declared outside its block",
            FlagRefusal::Entangled => {
                "a statement moves it and stores it, or copies a name into it"
            }
            FlagRefusal::StoredUnderAChoice => {
                "a store replaces a value another name may have been given by a choice"
            }
            FlagRefusal::StoreInsideExpression => "a store into it sits inside an expression",
            FlagRefusal::UnmarkedDoor => "it leaves where the walk cannot set a flag",
            FlagRefusal::StoreCannotSplit => {
                "a store into the shared value runs on some paths only"
            }
            FlagRefusal::DropMeetsJoin => "it is dropped by hand and joined to another name",
        }
    }
}

/// An owner set no flag serves.
pub(in crate::hir_passes::memory::drop_insertion) struct RefusedSet {
    pub(in crate::hir_passes::memory::drop_insertion) set: OwnerSet,
    pub(in crate::hir_passes::memory::drop_insertion) refusal: FlagRefusal,
}

impl Scan<'_> {
    /// Every clause of `set`, the need for a flag asked first so that a set
    /// which needs none is never reported as failing one.
    pub(super) fn serves(
        &self,
        set: &OwnerSet,
        departures: Departures<'_>,
        joins: &[CopyStore],
    ) -> Result<(), FlagRefusal> {
        let Some(owner_depth) = self.declared_at.get(&set.owner) else {
            return Err(FlagRefusal::OwnerUndeclared);
        };
        if !self.some_path_parts(set, *owner_depth, departures) {
            return Err(FlagRefusal::NothingConditional);
        }
        let entangled_by_copies = self.entangled_by_copies(joins);
        for member in set.members() {
            if entangled_by_copies.contains(&member) {
                return Err(FlagRefusal::Entangled);
            }
            self.serves_member(set, member, *owner_depth, departures)?;
        }
        match self.drops_leave_the_set_alone(set) {
            true => Ok(()),
            false => Err(FlagRefusal::DropMeetsJoin),
        }
    }

    /// The clauses one `member` of `set` answers on its own.
    fn serves_member(
        &self,
        set: &OwnerSet,
        member: LocalId,
        owner_depth: usize,
        departures: Departures<'_>,
    ) -> Result<(), FlagRefusal> {
        // The flag is declared beside the owner, so a member declared
        // outside the owner's block cannot read it:
        // `let words = { let t = …; t };` copies a temp whose block ends
        // before `words` is used.
        let sees_the_flag = self
            .declared_at
            .get(&member)
            .is_some_and(|depth| *depth >= owner_depth);
        if !sees_the_flag {
            return Err(FlagRefusal::MemberOutOfSight);
        }
        if self.entangled.contains(&member) {
            return Err(FlagRefusal::Entangled);
        }
        if self.stored_under_a_choice.contains(&member) {
            return Err(FlagRefusal::StoredUnderAChoice);
        }
        if self.stores.get(&member) != self.statement_stores.get(&member) {
            return Err(FlagRefusal::StoreInsideExpression);
        }
        if !self.leaves_only_through_marked_doors(member, departures) {
            return Err(FlagRefusal::UnmarkedDoor);
        }
        let splits = !set.has_aliases()
            || set.joined.contains(&member)
            || self.store_splits_the_value(member, owner_depth)
            || set.parted.contains(&member);
        match splits {
            true => Ok(()),
            false => Err(FlagRefusal::StoreCannotSplit),
        }
    }

    /// `true` when some path leaves the set's value while another keeps it.
    fn some_path_parts(
        &self,
        set: &OwnerSet,
        owner_depth: usize,
        departures: Departures<'_>,
    ) -> bool {
        let leaves_at_another_depth = |depths: Option<&HashSet<usize>>| {
            depths.is_some_and(|depths| depths.iter().any(|depth| *depth != owner_depth))
        };
        let moved_somewhere_else = set.members().any(|member| {
            let off_spine = self.moves_anywhere.get(&member) != self.spine_moves.get(&member);
            off_spine
                || leaves_at_another_depth(self.moved_at.get(&member))
                || leaves_at_another_depth(self.dropped_at.get(&member))
                || self.early_exits.moved_after_an_exit(member)
        });
        let holds_storage_of_another = set
            .members()
            .any(|member| self.borrowed_stores.contains(&member));
        let keeps_what_was_lent_on_some_paths = self.lent_starts.contains(set.owner)
            && !self.store_splits_the_value(set.owner, owner_depth);
        let judged_by_the_set_it_joins = set.adopted_by.is_some();
        moved_somewhere_else
            || holds_storage_of_another
            || keeps_what_was_lent_on_some_paths
            || judged_by_the_set_it_joins
            || self.a_store_parts_the_names(set, departures)
    }

    /// `true` when `member` never leaves, or leaves only through doors the walk
    /// marks.
    ///
    /// Asked of the doors this scan counted as well as of the moves the
    /// collector recorded: the table lists a door off the node alone, so a
    /// constructor argument whose object is never torn down is a door here and
    /// no move there. The collector refuses such a name a flag, and the scan
    /// must too, or the walk sets a flag at a door nothing walks through.
    fn leaves_only_through_marked_doors(
        &self,
        member: LocalId,
        departures: Departures<'_>,
    ) -> bool {
        let leaves = departures.all.contains(&member) || self.moves_anywhere.contains_key(&member);
        match leaves {
            true => departures.flaggable.contains(&member),
            false => true,
        }
    }

    /// `true` when no store into `member` displaces a value the rest of its set
    /// still names behind the walk's back: there is none, or every one is a
    /// statement of the owner's own block. The first runs on every path
    /// through the block, and the walk gives the name a value of its own there
    /// while the value it leaves keeps its flag (`bindings::split_store`); each
    /// later one displaces a value the name holds alone, under its own flag
    /// (`bindings::flagged_stores`). A store anywhere else runs on some paths
    /// only, which the split cannot follow ([`Scan::parts_from_the_value`]).
    pub(in super::super) fn store_splits_the_value(
        &self,
        member: LocalId,
        owner_depth: usize,
    ) -> bool {
        let Some(count) = self.stores.get(&member) else {
            return true;
        };
        self.statement_store_depths
            .get(&member)
            .is_some_and(|depths| {
                depths.len() == *count && depths.iter().all(|depth| *depth == owner_depth)
            })
    }

    /// `true` when `set` is not dropped by hand, or no join meets the drop.
    ///
    /// The flag belongs to the value, so a `drop` through any name that
    /// reaches it sets the one flag the scope release reads, and a store
    /// after it is ordered by the flag as a store after a move is: the
    /// displaced value is released behind the flag, and the stored one starts
    /// clear (`bindings::flagged_stores`, `bindings::split_store`). A join
    /// hands one name another set's value, whose flag the drop of the first
    /// one would have had to follow across the store.
    fn drops_leave_the_set_alone(&self, set: &OwnerSet) -> bool {
        let dropped = set
            .members()
            .any(|member| self.dropped_at.contains_key(&member));
        let joins_the_drop = !set.joined.is_empty() || set.adopted_by.is_some();
        !dropped || !joins_the_drop
    }
}

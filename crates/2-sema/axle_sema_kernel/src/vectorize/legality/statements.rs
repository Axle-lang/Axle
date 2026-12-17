//! The statement half of the legality checks: temporaries, reductions,
//! speculation and dependence, and the accesses the plan must guard.
//!
//! Entry: a [`Loop`] whose nodes passed their own checks. Exit: the [`Facts`]
//! completed with what the body stores, loads, reduces and owes, or the first
//! [`Refusal`].
//!
//! The dependence rule is the soundness argument. The chunk's statements run
//! in the body's order, but every lane of one statement runs together: a store
//! writes the elements of all lanes at once, and a load at a positive offset
//! then reads an element a lane of that store wrote — an iteration later than
//! the one reading it. So a load at a negative offset, or at a positive one
//! after an aliasing store, would see a value the scalar order had not produced
//! yet. A reduction's operand is read where the body wrote it; its accumulator
//! update is folded in after the chunk and aliases no buffer.

use std::collections::{HashMap, HashSet};

use super::check::{CoveredAccess, Facts};
use super::interleave::check_interleaving;
use super::loads::{reach, LoadSite, PlacedLoad, PlacedStore, Reach};
use crate::vectorize::access::{Access, AccessShape};
use crate::vectorize::description::{
    AccumulatorId, BufferId, ExprId, GuardOwed, Loop, ReduceOp, Stmt, TempId,
};
use crate::vectorize::lane::Lane;
use crate::vectorize::plan::{OwedAccess, Reassociation, Target};
use crate::vectorize::refusal::Refusal;

/// Statement-level rules: temporaries, reductions, dependence, speculation.
pub(in crate::vectorize) fn check_statements(
    loop_: &Loop,
    target: &Target,
    facts: &mut Facts,
) -> Result<(), Refusal> {
    let mut walk = StatementWalk {
        loop_,
        target,
        temps: HashMap::new(),
        reduced: HashSet::new(),
        loads: Vec::new(),
        stores: Vec::new(),
    };

    for (position, stmt) in loop_.stmts.iter().enumerate() {
        walk.check_statement(position, stmt, facts)?;
    }

    let StatementWalk { loads, stores, .. } = walk;
    if stores.is_empty() && !facts.reduces {
        return Err(Refusal::NoEffect);
    }
    check_speculation(&loads, &stores)?;
    check_interleaving(loop_, &loads, &stores)?;
    check_dependence(loop_, &loads, &stores)?;

    for load in &loads {
        facts.loaded.push(load.site.buffer);
        facts.record_access(load.site.buffer, load.site.shape, load.site.guard);
    }
    facts.stored = stores.iter().map(|store| store.buffer).collect();

    Ok(())
}

/// What the statements seen so far defined, reduced, loaded and stored.
struct StatementWalk<'l> {
    loop_: &'l Loop,
    target: &'l Target,
    temps: HashMap<TempId, Lane>,
    reduced: HashSet<AccumulatorId>,
    loads: Vec<PlacedLoad>,
    stores: Vec<PlacedStore>,
}

impl StatementWalk<'_> {
    fn check_statement(
        &mut self,
        position: usize,
        stmt: &Stmt,
        facts: &mut Facts,
    ) -> Result<(), Refusal> {
        match stmt {
            Stmt::Unsupported(why) => Err(Refusal::Unsupported(*why)),
            Stmt::Let { temp, value } => {
                let lane = self.read(position, *value)?;

                match self.temps.insert(*temp, lane) {
                    None => Ok(()),
                    Some(_) => Err(Refusal::TemporaryNotDefined),
                }
            }
            Stmt::Store { access, value } => {
                self.read(position, *value)?;
                access.require_at_induction()?;
                self.stores.push(PlacedStore {
                    position,
                    buffer: access.buffer,
                });
                facts.record_access(access.buffer, AccessShape::Unit { offset: 0 }, access.guard);
                Ok(())
            }
            Stmt::Reduce {
                accumulator,
                op,
                operand,
            } => {
                let lane = self.read(position, *operand)?;
                op.require_reducible_in(lane, self.target)?;

                if !self.reduced.insert(*accumulator) {
                    return Err(Refusal::AccumulatorReducedTwice);
                }
                facts.reduces = true;
                Ok(())
            }
        }
    }

    /// The lane of the value `root` computes for the statement at `position`,
    /// once every temporary it names is defined and its loads are recorded.
    fn read(&mut self, position: usize, root: ExprId) -> Result<Lane, Refusal> {
        let seen = reach(self.loop_, root)?;
        seen.require_defined(&self.temps)?;
        let lane = self
            .loop_
            .node(root)
            .ok_or(Refusal::MalformedDescription)?
            .lane;

        let placed = seen
            .loads
            .into_iter()
            .map(|site| PlacedLoad { position, site });
        self.loads.extend(placed);
        Ok(lane)
    }
}

impl Facts {
    /// Record what an access of `buffer` owes and what its guard covers.
    fn record_access(&mut self, buffer: BufferId, shape: AccessShape, guard: GuardOwed) {
        if guard == GuardOwed::Precheck {
            self.owe(buffer, shape);
        }
        self.cover(buffer, shape, guard);
    }

    fn owe(&mut self, buffer: BufferId, shape: AccessShape) {
        let owed = OwedAccess {
            buffer,
            stride: shape.stride(),
            offset: shape.offset(),
        };

        if !self.owed.contains(&owed) {
            self.owed.push(owed);
        }
    }

    /// Record a plain-element access whose guard covers its whole index range.
    /// A member of a record has no entry: its index is a product, which the
    /// language lowers with no overflow claim.
    fn cover(&mut self, buffer: BufferId, shape: AccessShape, guard: GuardOwed) {
        let AccessShape::Unit { offset } = shape else {
            return;
        };

        let covered = CoveredAccess { buffer, offset };
        if guard.covers_the_range() && !self.covered.contains(&covered) {
            self.covered.push(covered);
        }
    }
}

impl Reach {
    /// Every temporary the tree names is defined, in the lane it is read in.
    fn require_defined(&self, temps: &HashMap<TempId, Lane>) -> Result<(), Refusal> {
        for (temp, lane) in &self.temps {
            match temps.get(temp) {
                Some(defined) if defined == lane => {}
                Some(_) => return Err(Refusal::MalformedDescription),
                None => return Err(Refusal::TemporaryNotDefined),
            }
        }

        Ok(())
    }
}

impl Access {
    /// A store sits at the induction's own element.
    fn require_at_induction(&self) -> Result<(), Refusal> {
        match self.offset()? {
            0 => Ok(()),
            _ => Err(Refusal::StoreNotAtInduction),
        }
    }
}

impl ReduceOp {
    /// A float reduction reorders its additions across lanes, which only a
    /// target that may reassociate accepts, and has no bitwise form.
    fn require_reducible_in(self, lane: Lane, target: &Target) -> Result<(), Refusal> {
        if !lane.is_float() {
            return Ok(());
        }

        if self.is_bitwise() {
            return Err(Refusal::BitwiseReductionOnFloat);
        }

        match target.reassociation {
            Reassociation::Allowed => Ok(()),
            Reassociation::Forbidden => Err(Refusal::FloatReassociation),
        }
    }
}

/// A load under a select arm, or under the right clause of a joined mask, is
/// evaluated for lanes the scalar loop skips, so it must name a place the
/// iteration reaches anyway: an unconditional load of the same offset, or the
/// store's own destination.
fn check_speculation(loads: &[PlacedLoad], stores: &[PlacedStore]) -> Result<(), Refusal> {
    let read_anyway = |site: &LoadSite| {
        loads.iter().any(|other| {
            !other.site.speculative
                && other.site.buffer == site.buffer
                && other.site.shape == site.shape
        })
    };

    let stored_there = |site: &LoadSite| {
        site.shape == AccessShape::Unit { offset: 0 }
            && stores.iter().any(|store| store.buffer == site.buffer)
    };

    let unreached = loads
        .iter()
        .map(|load| &load.site)
        .any(|site| site.speculative && !read_anyway(site) && !stored_there(site));
    match unreached {
        true => Err(Refusal::SpeculatedLoadUnreached),
        false => Ok(()),
    }
}

fn check_dependence(
    loop_: &Loop,
    loads: &[PlacedLoad],
    stores: &[PlacedStore],
) -> Result<(), Refusal> {
    for load in loads {
        for store in stores {
            if loop_.may_alias(load.site.buffer, store.buffer) && load.is_carried_from(store) {
                return Err(Refusal::LoopCarriedDependence);
            }
        }
    }

    Ok(())
}

impl PlacedLoad {
    /// Whether this load reads what `store`, into a buffer that may be the
    /// same one, wrote in another iteration: an element behind the induction,
    /// or one ahead of it that an earlier statement of the body already wrote.
    fn is_carried_from(&self, store: &PlacedStore) -> bool {
        let written_before_the_read = store.position < self.position;

        match self.site.shape {
            AccessShape::Unit { offset } => offset < 0 || (written_before_the_read && offset != 0),
            // `check_interleaving` refuses an aliasing record first; the rule
            // holds here too, whatever the order of the checks.
            AccessShape::Member { .. } => true,
        }
    }
}

//! The one walk over the untouched body that gathers, per local, what the
//! drop-flag clauses read, and the verdict that reads it.
//!
//! Entry: the body, with the door table the walk marks from. Exit: the owner
//! sets every clause accepts.

mod exits;
mod serves;
mod stored;
mod unowned_start;
mod walk;

use std::collections::{HashMap, HashSet};

use axle_hir_core::ids::LocalId;
use axle_hir_core::verdict::LocalRole;

use axle_hir::expr::{HirExpr, HirExprKind, HirLValue};
use axle_hir::program::HirFunction;
use axle_hir::stmt::{HirForLoopStmt, HirVariableDecl};
use axle_hir::visitor::HirVisit;

use super::early_exits::EarlyExits;
use super::joins::{CopyStore, StatementCopy};
use super::parted::{PartingFacts, ReleaseSlot};
use crate::hir_passes::memory::drop_insertion::bindings::departure_doors::DepartureDoors;
use crate::hir_passes::memory::drop_insertion::bindings::null_start::NullStarts;
use crate::hir_passes::memory::drop_insertion::bindings::owner_set::OwnerSet;
use crate::hir_passes::memory::drop_insertion::bindings::reclaimable_ty::ReclaimableTypes;
use crate::hir_passes::memory::drop_insertion::bindings::release_by_name::ReleaseByName;
use crate::hir_passes::memory::drop_insertion::program::callee_returns::CalleeReturns;
pub(in crate::hir_passes::memory::drop_insertion) use serves::{FlagRefusal, RefusedSet};
use unowned_start::UnownedStarts;

/// What the move collector knows of the body's departures.
#[derive(Clone, Copy)]
pub(in crate::hir_passes::memory::drop_insertion) struct Departures<'a> {
    /// Every local some departure takes out of its scope.
    pub(in crate::hir_passes::memory::drop_insertion) all: &'a HashSet<LocalId>,
    /// The locals that leave only through doors the walk marks, in code it
    /// reads in place (`bindings::moved_out::MovedLocals::flaggable`).
    pub(in crate::hir_passes::memory::drop_insertion) flaggable: &'a HashSet<LocalId>,
}

/// What the scan answers about one body.
pub(in crate::hir_passes::memory::drop_insertion) struct FlagCandidates {
    /// The owner sets a drop flag can serve.
    pub(in crate::hir_passes::memory::drop_insertion) sets: Vec<OwnerSet>,
    /// The locals a store on some paths only gives storage of another owner.
    /// One no flag serves must release nothing: past the store its exit would
    /// free what that owner still holds.
    pub(in crate::hir_passes::memory::drop_insertion) lent_on_some_paths: Vec<LocalId>,
    /// The owners of the served sets that start on nothing this body releases.
    pub(in crate::hir_passes::memory::drop_insertion) unowned_starts: HashSet<LocalId>,
    /// The owner sets no flag serves, each with the clause that refused it.
    pub(in crate::hir_passes::memory::drop_insertion) refused: Vec<RefusedSet>,
}

/// The owner sets of `f`'s body a drop flag can serve, and the locals only a
/// flag keeps from releasing a loan.
pub(in crate::hir_passes::memory::drop_insertion) fn flag_candidates(
    f: &HirFunction,
    doors: DepartureDoors<'_>,
    results: CalleeReturns<'_>,
    types: ReclaimableTypes<'_>,
    null_starts: &NullStarts,
    departures: Departures<'_>,
) -> FlagCandidates {
    let mut scan = Scan {
        doors,
        results,
        types,
        null_starts,
        unowned_starts: UnownedStarts::of(f),
        transferred: f.locals_in_role(LocalRole::TransferredParam),
        release_slot: match f.is_machine() {
            true => ReleaseSlot::StaysPut,
            false => ReleaseSlot::MayMove,
        },
        depth: 0,
        declared_at: HashMap::new(),
        acquired: Vec::new(),
        copies: HashMap::new(),
        loop_inits: HashSet::new(),
        moved_at: HashMap::new(),
        dropped_at: HashMap::new(),
        spine_moves: HashMap::new(),
        moves_anywhere: HashMap::new(),
        entangled: HashSet::new(),
        copy_stores: Vec::new(),
        statement_copies: Vec::new(),
        stores: HashMap::new(),
        chosen: HashSet::new(),
        stored_under_a_choice: HashSet::new(),
        borrowed_stores: HashSet::new(),
        loans: HashSet::new(),
        statement_stores: HashMap::new(),
        statement_store_depths: HashMap::new(),
        parting: PartingFacts::default(),
        early_exits: EarlyExits::default(),
    };
    scan.visit_block(&f.body);
    scan.acquired.extend(scan.unowned_starts.given_a_value());
    let (sets, refused) = scan.verdict(departures);
    let owners = sets.iter().map(|set| set.owner);
    FlagCandidates {
        unowned_starts: owners
            .filter(|owner| scan.unowned_starts.contains(*owner))
            .collect(),
        sets,
        lent_on_some_paths: scan.lent_on_some_paths(),
        refused,
    }
}

/// What one walk over the body gathers, per local.
pub(super) struct Scan<'a> {
    /// The doors a local leaves by, read as the walk marks them.
    pub(super) doors: DepartureDoors<'a>,
    /// What a callee leaves the caller: whether a call's result is storage the
    /// binding solely owns.
    pub(super) results: CalleeReturns<'a>,
    /// The types a release of a local frees outright.
    pub(super) types: ReclaimableTypes<'a>,
    /// The bindings that start at null and own what a store gives them.
    pub(super) null_starts: &'a NullStarts,
    /// The bindings that start on nothing this body releases.
    pub(super) unowned_starts: UnownedStarts,
    /// The bindings of `own` parameters handed on along some paths only
    /// (`bindings::own_param_binding`): storage the caller transferred, which
    /// the binding releases as it would an allocation of its own.
    pub(super) transferred: HashSet<LocalId>,
    /// Whether a value's release may move between names, which decides
    /// whether a member stored in the owner's block splits the value or parts
    /// from it.
    pub(super) release_slot: ReleaseSlot,
    /// How many blocks deep the visit is; the body is the first.
    pub(super) depth: usize,
    /// The block depth each `let` was written at.
    pub(super) declared_at: HashMap<LocalId, usize>,
    /// The locals the body solely owns the storage of: their initialiser
    /// delivers it, or a store does after a null or a lent value.
    pub(super) acquired: Vec<LocalId>,
    /// Each `let` whose initialiser is another local, with that local.
    pub(super) copies: HashMap<LocalId, LocalId>,
    /// The locals a `for` header declares: a join never covers one, since the
    /// header's binding lives across the iterations the store sits in.
    pub(super) loop_inits: HashSet<LocalId>,
    /// The block depths a door on a statement's spine moves each local from.
    pub(super) moved_at: HashMap<LocalId, HashSet<usize>>,
    /// The block depths a `drop` of each local is written at.
    pub(super) dropped_at: HashMap<LocalId, HashSet<usize>>,
    /// How many spine doors move each local.
    pub(super) spine_moves: HashMap<LocalId, usize>,
    /// How many doors anywhere move each local: more than on the spine is a
    /// move under a condition or a short-circuit.
    pub(super) moves_anywhere: HashMap<LocalId, usize>,
    /// The locals moved by the statement that also stores into them.
    pub(super) entangled: HashSet<LocalId>,
    /// Every store of a name into a local, wherever it sits.
    pub(super) copy_stores: Vec<CopyStore>,
    /// The copy stores that are a statement of their own, with what the join
    /// needs to know of where they sit.
    pub(super) statement_copies: Vec<StatementCopy>,
    /// Every store into a local, wherever it sits.
    pub(super) stores: HashMap<LocalId, usize>,
    /// The locals a choice may have given a second name, `let b = c ? a : d;`. Which
    /// one `b` names is known at run time only, so neither set counts `b`.
    pub(super) chosen: HashSet<LocalId>,
    /// The locals stored into while the name of such a choice may still read the
    /// value they held.
    pub(super) stored_under_a_choice: HashSet<LocalId>,
    /// The locals some store, or one branch of their initialiser, gives storage
    /// that already had an owner: past it, the name's scope exit frees what it
    /// holds on the other paths only.
    pub(super) borrowed_stores: HashSet<LocalId>,
    /// The locals some store gives storage of another owner that is no other
    /// name of this body: a parameter, a field, a call's answer that may be one.
    pub(super) loans: HashSet<LocalId>,
    /// The stores that are a statement, or a block's tail, by themselves.
    pub(super) statement_stores: HashMap<LocalId, usize>,
    /// The block depth of each store that is a statement of its own, per local.
    pub(super) statement_store_depths: HashMap<LocalId, Vec<usize>>,
    /// What decides whether a member stored into off the split parts from
    /// its set's value.
    pub(super) parting: PartingFacts,
    /// The spine moves a `return`, `throw`, `break` or `continue` written
    /// earlier can skip: conditional whatever their block depth.
    pub(super) early_exits: EarlyExits,
}

impl Scan<'_> {
    /// The owner sets that pass every clause, each join kept only while both
    /// of its sets pass, beside the ones refused and why.
    fn verdict(&self, departures: Departures<'_>) -> (Vec<OwnerSet>, Vec<RefusedSet>) {
        let mut joins = self.approved_joins();
        loop {
            let mut sets = Vec::new();
            let mut refused = Vec::new();
            for set in self.owner_sets(&joins) {
                let set = self.with_parted(set, departures);
                match self.serves(&set, departures, &joins) {
                    Ok(()) => sets.push(set),
                    Err(refusal) => refused.push(RefusedSet { set, refusal }),
                }
            }
            let served: HashSet<LocalId> = sets.iter().map(|set| set.owner).collect();
            let before = joins.len();
            joins.retain(|join| served.contains(&join.target) && served.contains(&join.source));
            if joins.len() == before {
                return (sets, refused);
            }
        }
    }

    /// Each acquired binding with the names that copy it and the owners joined
    /// to it by a store.
    fn owner_sets(&self, joins: &[CopyStore]) -> Vec<OwnerSet> {
        self.acquired
            .iter()
            .map(|owner| OwnerSet {
                owner: *owner,
                aliases: self.aliases_of(*owner),
                joined: joins
                    .iter()
                    .filter(|join| join.source == *owner)
                    .map(|join| join.target)
                    .collect(),
                adopted_by: joins
                    .iter()
                    .find(|join| join.target == *owner)
                    .map(|join| join.source),
                parted: Vec::new(),
            })
            .collect()
    }

    /// The copies whose chain of `let`s ends at `owner`, in declaration order.
    fn aliases_of(&self, owner: LocalId) -> Vec<LocalId> {
        let mut aliases: Vec<LocalId> = self
            .copies
            .keys()
            .copied()
            .filter(|copy| self.copy_chain_ends_at(*copy) == Some(owner))
            .collect();
        aliases.sort();
        aliases
    }

    /// The binding a chain of copies starts from. Each link was declared after
    /// its source, so the chain is as long as the copies at most.
    fn copy_chain_ends_at(&self, copy: LocalId) -> Option<LocalId> {
        let mut at = copy;
        for _ in 0..=self.copies.len() {
            match self.copies.get(&at) {
                Some(source) => at = *source,
                None => return Some(at),
            }
        }
        None
    }

    fn note_declaration(&mut self, decl: &HirVariableDecl) {
        self.declared_at.insert(decl.local, self.depth);
        self.parting.note_declaration(decl.local, &decl.ty);
        if self.null_starts.contains(decl.local) {
            self.acquired.push(decl.local);
            return;
        }
        // A cancel tears a machine's frame down by its slots, whatever a flag says.
        let release_reads_a_flag = self.release_slot == ReleaseSlot::MayMove;
        if release_reads_a_flag && self.types.admits(&decl.ty) {
            self.unowned_starts.note_declaration(decl, self.types);
        }
        let Some(init) = &decl.init else {
            return;
        };
        let partly_owned = self.types.admits(&decl.ty)
            && self.results.release_by_name(init) == ReleaseByName::ServesSomeBranches;
        if partly_owned {
            self.borrowed_stores.insert(decl.local);
        }
        let acquired = partly_owned
            || self.delivers_owned_storage(init)
            || self.transferred.contains(&decl.local);
        if acquired {
            self.acquired.push(decl.local);
        }
        self.chosen.extend(init.locals_chosen());
        if let Some(source) = self.results.local_named_by(init) {
            self.copies.insert(decl.local, source);
        }
    }

    /// `true` when `init` hands the binding storage nothing else names.
    ///
    /// The walk asks the same question again at the declaration
    /// (`Walker::flag_intent`) with the tables it holds, so this answer only
    /// has to keep out the bindings that can never pass it.
    pub(super) fn delivers_owned_storage(&self, init: &HirExpr) -> bool {
        self.results.is_freed_by_its_name(init)
    }

    fn note_loop_header(&mut self, header: &HirForLoopStmt) {
        self.loop_inits.extend(header.header_local());
    }

    /// A statement, or a block's tail: the shapes the walk reads in place.
    fn note_statement(&mut self, expr: &HirExpr) {
        let moved = self.note_spine_moves(expr);
        let HirExprKind::Assign(assign) = &expr.kind else {
            return;
        };
        let HirLValue::Local(target) = &assign.target else {
            return;
        };
        *self.statement_stores.entry(*target).or_default() += 1;
        if moved.contains(target) && !self.delivers_owned_storage(&assign.value) {
            self.entangled.insert(*target);
        }
    }

    /// Record the depth of `expr` when it is a statement storing into a local.
    ///
    /// Asked of statements only: the split of a shared value is placed among a
    /// block's statements, and a store parked in a block's tail is not one.
    fn note_statement_store_depth(&mut self, expr: &HirExpr) {
        let HirExprKind::Assign(assign) = &expr.kind else {
            return;
        };
        if let HirLValue::Local(target) = &assign.target {
            self.statement_store_depths
                .entry(*target)
                .or_default()
                .push(self.depth);
        }
    }

    /// Count the moves on the spine of `expr`, which runs whenever the
    /// statement holding it runs: an expression statement, a block's tail, a
    /// `let` initialiser or a `return` value. A move there is unconditional at
    /// its depth; counting it off the spine would flag a value that always
    /// leaves, and file a caller release the new holder already owns.
    fn note_spine_moves(&mut self, expr: &HirExpr) -> Vec<LocalId> {
        let moved: Vec<LocalId> = self
            .doors
            .on_spine(expr)
            .into_iter()
            .map(|door| door.local)
            .collect();
        for local in &moved {
            self.moved_at.entry(*local).or_default().insert(self.depth);
            *self.spine_moves.entry(*local).or_default() += 1;
        }
        moved
    }
}

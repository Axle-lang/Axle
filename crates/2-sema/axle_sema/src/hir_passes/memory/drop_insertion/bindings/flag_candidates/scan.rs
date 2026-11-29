//! The one walk over the untouched body that gathers, per local, what the
//! drop-flag clauses read, and the verdict that reads it.
//!
//! Entry: the body, with the door table the walk marks from. Exit: the owner
//! sets every clause accepts.

mod exits;

use std::collections::{HashMap, HashSet};

use axle_hir::visitor::{walk_hir_block, walk_hir_expr, walk_hir_stmt, HirVisit};
use axle_hir::{
    HirBlock, HirExpr, HirExprKind, HirForLoopStmt, HirFunction, HirLValue, HirStmt, HirStmtKind,
    HirVariableDecl, LocalId, LocalRole,
};

use super::early_exits::EarlyExits;
use super::joins::{CopyStore, StatementCopy};
use super::parted::{PartingFacts, ReleaseSlot, ValueExit};
use crate::hir_passes::memory::drop_insertion::bindings::departure_doors::DepartureDoors;
use crate::hir_passes::memory::drop_insertion::bindings::fresh_storage::FreshStorage;
use crate::hir_passes::memory::drop_insertion::bindings::owner_set::OwnerSet;
use crate::hir_passes::memory::drop_insertion::program::callee_returns::CalleeReturns;

/// What the move collector knows of the body's departures.
#[derive(Clone, Copy)]
pub(in crate::hir_passes::memory::drop_insertion) struct Departures<'a> {
    /// Every local some departure takes out of its scope.
    pub(in crate::hir_passes::memory::drop_insertion) all: &'a HashSet<LocalId>,
    /// The locals that leave only through doors the walk marks, in code it
    /// reads in place (`bindings::moved_out::MovedLocals::flaggable`).
    pub(in crate::hir_passes::memory::drop_insertion) flaggable: &'a HashSet<LocalId>,
}

/// The owner sets of `f`'s body a drop flag can serve.
pub(in crate::hir_passes::memory::drop_insertion) fn flag_candidates(
    f: &HirFunction,
    doors: DepartureDoors<'_>,
    results: CalleeReturns<'_>,
    departures: Departures<'_>,
) -> Vec<OwnerSet> {
    let mut scan = Scan {
        doors,
        results,
        transferred: f.locals_stamped(|local| local.role == LocalRole::TransferredParam),
        release_slot: match f.is_async {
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
        statement_stores: HashMap::new(),
        statement_store_depths: HashMap::new(),
        parting: PartingFacts::default(),
        early_exits: EarlyExits::default(),
    };
    scan.visit_block(&f.body);
    scan.verdict(departures)
}

/// What one walk over the body gathers, per local.
pub(super) struct Scan<'a> {
    /// The doors a local leaves by, read as the walk marks them.
    pub(super) doors: DepartureDoors<'a>,
    /// What a callee leaves the caller: whether a call's result is storage the
    /// binding solely owns.
    pub(super) results: CalleeReturns<'a>,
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
    /// The locals whose initialiser delivers storage the body solely owns: a
    /// bare heap allocation, or a call that hands its result over.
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
    /// of its sets pass.
    fn verdict(&self, departures: Departures<'_>) -> Vec<OwnerSet> {
        let mut joins = self.approved_joins();
        loop {
            let sets: Vec<OwnerSet> = self
                .owner_sets(&joins)
                .into_iter()
                .map(|set| self.with_parted(set, departures))
                .filter(|set| self.serves(set, departures, &joins))
                .collect();
            let served: HashSet<LocalId> = sets.iter().map(|set| set.owner).collect();
            let before = joins.len();
            joins.retain(|join| served.contains(&join.target) && served.contains(&join.source));
            if joins.len() == before {
                return sets;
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
        aliases.sort_by_key(|alias| alias.0);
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

    fn serves(&self, set: &OwnerSet, departures: Departures<'_>, joins: &[CopyStore]) -> bool {
        let Some(owner_depth) = self.declared_at.get(&set.owner) else {
            return false;
        };
        let entangled_by_copies = self.entangled_by_copies(joins);
        // The flag is declared beside the owner, so a member declared outside the
        // owner's block cannot read it: `let words = { let t = …; t };` copies a
        // temp whose block ends before `words` is used.
        let sees_the_flag = |member: &LocalId| {
            self.declared_at
                .get(member)
                .is_some_and(|depth| depth >= owner_depth)
        };
        let every_member_is_sound = set.members().all(|member| {
            sees_the_flag(&member)
                && !self.entangled.contains(&member)
                && !entangled_by_copies.contains(&member)
                && self.stores.get(&member) == self.statement_stores.get(&member)
                && self.leaves_only_through_marked_doors(member, departures)
                && (!set.has_aliases()
                    || set.joined.contains(&member)
                    || self.store_splits_the_value(member, *owner_depth)
                    || set.parted.contains(&member))
        });
        let leaves_at_another_depth = |depths: Option<&HashSet<usize>>| {
            depths.is_some_and(|depths| depths.iter().any(|depth| depth != owner_depth))
        };
        let moved_somewhere_else = set.members().any(|member| {
            let off_spine = self.moves_anywhere.get(&member) != self.spine_moves.get(&member);
            off_spine
                || leaves_at_another_depth(self.moved_at.get(&member))
                || leaves_at_another_depth(self.dropped_at.get(&member))
                || self.early_exits.moved_after_an_exit(member)
        });
        let judged_by_the_set_it_joins = set.adopted_by.is_some();
        let a_store_parts_the_names = self.a_store_parts_the_names(set, departures);
        every_member_is_sound
            && self.drops_leave_the_set_alone(set)
            && (moved_somewhere_else || judged_by_the_set_it_joins || a_store_parts_the_names)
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
    pub(super) fn store_splits_the_value(&self, member: LocalId, owner_depth: usize) -> bool {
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

    fn note_declaration(&mut self, decl: &HirVariableDecl) {
        self.declared_at.insert(decl.local, self.depth);
        self.parting.note_declaration(decl.local, &decl.ty);
        let Some(init) = &decl.init else {
            return;
        };
        if self.delivers_owned_storage(init) || self.transferred.contains(&decl.local) {
            self.acquired.push(decl.local);
        }
        if let Some(source) = self.results.local_named_by(init) {
            self.copies.insert(decl.local, source);
        }
    }

    /// `true` when `init` hands the binding storage nothing else names.
    ///
    /// The walk asks the same question again at the declaration
    /// (`Walker::flag_intent`) with the tables it holds, so this answer only
    /// has to keep out the bindings that can never pass it.
    fn delivers_owned_storage(&self, init: &HirExpr) -> bool {
        FreshStorage::of(init, self.results).is_released_by_the_binding()
    }

    fn note_loop_header(&mut self, header: &HirForLoopStmt) {
        let Some(init) = header.init.as_deref() else {
            return;
        };
        if let HirStmtKind::VariableDecl(decl) = &init.kind {
            self.loop_inits.insert(decl.local);
        }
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

impl HirVisit for Scan<'_> {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        self.parting.enter_statement();
        if let HirStmtKind::VariableDecl(decl) = &stmt.kind {
            self.note_declaration(decl);
        }
        if let HirStmtKind::ForLoop(header) = &stmt.kind {
            self.note_loop_header(header);
        }
        if let HirStmtKind::Free(operand) = &stmt.kind {
            if let Some(local) = operand.peel_to_local() {
                self.dropped_at.entry(local).or_default().insert(self.depth);
            }
        }
        if let HirStmtKind::Expression(expr) = &stmt.kind {
            self.note_statement(expr);
            self.note_statement_copy(expr);
            self.note_statement_store_depth(expr);
        }
        if let HirStmtKind::VariableDecl(HirVariableDecl {
            init: Some(init), ..
        }) = &stmt.kind
        {
            self.note_spine_moves(init);
        }
        if let HirStmtKind::Return(Some(value)) = &stmt.kind {
            self.note_spine_moves(value);
            self.parting.note_exit_value(value);
            self.parting.note_value_leaving_by(value, ValueExit::Return);
        }
        if let HirStmtKind::Throw(thrown) = &stmt.kind {
            self.parting
                .note_value_leaving_by(&thrown.value, ValueExit::Throw);
        }
        self.note_exits_of_statement(stmt);
        walk_hir_stmt(self, stmt);
    }

    fn visit_block(&mut self, block: &HirBlock) {
        self.depth += 1;
        if let Some(result) = &block.result {
            self.note_statement(result);
            if self.depth == 1 {
                self.parting.note_exit_value(result);
            }
        }
        walk_hir_block(self, block);
        if let Some(result) = &block.result {
            self.note_exits_of_block_result(result);
        }
        self.depth -= 1;
    }

    fn visit_expr(&mut self, expr: &HirExpr) {
        for door in self.doors.at(expr) {
            *self.moves_anywhere.entry(door.local).or_default() += 1;
        }
        if let HirExprKind::Assign(assign) = &expr.kind {
            if let HirLValue::Local(target) = &assign.target {
                *self.stores.entry(*target).or_default() += 1;
                let owned = self.delivers_owned_storage(&assign.value);
                self.parting.note_store(*target, owned);
                if let Some(source) = self.results.local_that_is(&assign.value) {
                    self.copy_stores.push(CopyStore {
                        target: *target,
                        source,
                    });
                }
            }
        }
        walk_hir_expr(self, expr);
    }
}

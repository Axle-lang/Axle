//! Drop flags: a local that leaves its frame on some paths only still releases
//! on the others.
//!
//! A name that leaves through a door (`bindings::departure_doors`) — an `own`
//! argument, a constructor argument, a store into a field, a slot or through a
//! pointer, an enum payload, a `share` — is released by its new holder, so its
//! scope-exit release must not run on that path. When the door sits under a
//! branch the release has to run on the path that skipped it, and which path ran
//! is a fact only the program knows. The walk therefore mints a boolean local
//! beside the binding and states the fact in ordinary HIR:
//!
//! ```text
//! let a = new T();   let __moved$a = false;
//! __moved$a = true;  eat(a);                      // ahead of the call
//! if (!__moved$a) { release(a); }                 // every exit that releases `a`
//! ```
//!
//! The flag is set **before** the statement that moves, not after it: a callee
//! that raises has taken the value, and a handler of this frame that resumes
//! past the call would otherwise find the flag clear and release a value that is
//! gone. A raise ahead of the call, in an argument, leaves the flag set over a
//! value nobody took, which leaks and never frees twice.
//!
//! The planner and the walk read one door table, and the walk counts the doors
//! of each flagged name it reaches: a door planned and never reached would
//! leave the flag clear while the value leaves, so the pass refuses the body
//! with an internal error rather than emit it (`Walker::check_door_marks`).
//!
//! A store into the name displaces the value it held, which only a clear flag
//! lets the store release (`bindings::flagged_stores`). Every release the pass
//! files for the name goes through [`Walker::guarded_by_drop_flag`], so the
//! scope exit, a `return`, a `break`, and every unwind edge read the same flag.
//!
//! Which locals qualify is `bindings::flag_candidates`, read before the walk.
//! The declaration decides the rest: a candidate whose release cannot be filed
//! under its own name keeps being withheld, which leaks and never frees twice.
//!
//! Entry: the candidate set, with the candidates' withholding lifted from the
//! release ledger. Exit: each candidate is either enrolled, with a flag declared
//! right after it and its release filed, or withheld again.

use std::collections::{BTreeMap, HashMap, HashSet};

use axle_diagnostics::Span;
use axle_hir_core::ids::LocalId;

use axle_hir::expr::{HirExpr, HirExprKind, HirLValue};
use axle_hir::program::HirFunction;
use axle_hir::stmt::{HirStmt, HirVariableDecl};

use axle_sema_ownership::backing::BackingId;
use axle_sema_ownership::ledger::ReleaseLedger;

use super::departure_doors::{DepartureDoors, Door};
use super::door_marks::DoorMarks;
use super::flag_candidates::{flag_candidates, Departures};
use super::owner_set::OwnerSet;
use super::split_store::{DepartureMark, PartedMembers};
use crate::hir_passes::memory::drop_insertion::ledger::release::{Backed, ReleasePlan, Withheld};
use crate::hir_passes::memory::drop_insertion::program::callee_returns::CalleeReturns;
use crate::hir_passes::memory::drop_insertion::walk::walker::Walker;

/// What the pre-walk knows when it plans the flags of one body.
pub(in super::super) struct FlagInputs<'a> {
    /// The doors a local leaves by.
    pub(in super::super) doors: DepartureDoors<'a>,
    /// How many times each door is passed, as the planner counted them.
    pub(in super::super) door_counts: &'a HashMap<Door, usize>,
    /// What a callee leaves its caller: which call results are storage the
    /// binding they initialise solely owns.
    pub(in super::super) results: CalleeReturns<'a>,
    /// How the body's locals leave it.
    pub(in super::super) departures: Departures<'a>,
    /// Every withholding the body's own text implies, with its reason.
    pub(in super::super) withheld: &'a [(LocalId, Withheld)],
}

/// The state of a flag: whether the value its local names was handed on.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(in super::super) enum FlagState {
    /// The local still holds a value this scope releases.
    Clear,
    /// The value left, or the local names storage this scope does not release.
    Set,
}

/// What the walk decides about a binding when it reaches the declaration.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(in super::super) enum FlagIntent {
    /// The pre-walk named no flag for the binding.
    NoFlag,
    /// A candidate that holds storage this body owns: file its release and mint
    /// the flag.
    Mint(LocalId),
    /// A name that copies the owner of a flagged value: it reaches the owner's
    /// backing, so it reads that value's flag and the move of either sets the
    /// one the release reads.
    Join(LocalId),
    /// A candidate whose value this body does not own, so nothing releases it
    /// here: it is withheld, as a name moved on every path is.
    Withhold(LocalId),
}

/// The flags of one body: the planned candidates, and the flag of each value.
///
/// A flag belongs to a **value**, the ledger backing it was minted for, not to
/// a name: every name that reaches the value reads its flag, and a store that
/// gives a name a new backing gives it that backing's flag. Which names share a
/// value at a walk position is the ledger's answer, never a second table here.
#[derive(Debug, Default)]
pub(in super::super) struct DropFlags {
    /// The owners of the planned sets.
    candidates: HashSet<LocalId>,
    /// The aliases of the planned sets: each reaches its owner's backing from
    /// its declaration on, and so reads that backing's flag.
    aliases: HashSet<LocalId>,
    /// Each owner that a statement `owner = source;` joins to the set of
    /// `source`, with that source.
    joins: HashMap<LocalId, LocalId>,
    /// The flag of each value, keyed by the backing it was minted for. Ordered,
    /// so a key two merges folded together answers the same flag every run.
    minted: BTreeMap<BackingId, LocalId>,
    /// The members that part from their set's value (`bindings::split_store`).
    parted: PartedMembers,
    /// The doors of the members, planned and reached.
    door_marks: DoorMarks,
}

impl DropFlags {
    /// The candidates of `f`.
    ///
    /// A machine is planned like any other: the flag is a body local, so the
    /// frame rewrite gives it a field beside the binding it guards, and every
    /// guard that reads it, in the statement stream or on an unwind edge,
    /// addresses that field.
    pub(in super::super) fn planned(f: &HirFunction, inputs: FlagInputs<'_>) -> Self {
        let sets = OwnerSet::keep_joined_pairs(
            flag_candidates(f, inputs.doors, inputs.results, inputs.departures)
                .into_iter()
                .filter(|set| {
                    set.members()
                        .all(|member| inputs.leaves_the_flag_alone(member))
                })
                .collect(),
        );
        let candidates = sets.iter().map(|set| set.owner).collect();
        let aliases = sets
            .iter()
            .flat_map(|set| set.aliases.iter().copied())
            .collect();
        let joins = sets
            .iter()
            .filter_map(|set| set.adopted_by.map(|source| (set.owner, source)))
            .collect();
        Self {
            candidates,
            aliases,
            joins,
            minted: BTreeMap::new(),
            door_marks: DoorMarks::planned(&sets, inputs.door_counts),
            parted: PartedMembers::of(&sets),
        }
    }

    /// The doors of the members, planned and reached.
    pub(in super::super) fn door_marks(&self) -> &DoorMarks {
        &self.door_marks
    }

    /// The doors of the members, for the walk counting the ones it reaches.
    pub(in super::super) fn door_marks_mut(&mut self) -> &mut DoorMarks {
        &mut self.door_marks
    }

    /// The members that part from their set's value.
    pub(in super::super) fn parted(&self) -> &PartedMembers {
        &self.parted
    }

    /// The parted members, for the walk recording the flag each declares.
    pub(in super::super) fn parted_mut(&mut self) -> &mut PartedMembers {
        &mut self.parted
    }

    /// `withheld` without the departures a flag answers for.
    pub(in super::super) fn without_flagged_moves(
        &self,
        withheld: Vec<(LocalId, Withheld)>,
    ) -> Vec<(LocalId, Withheld)> {
        withheld
            .into_iter()
            .filter(|(local, reason)| !(self.is_member(*local) && reason.is_answered_by_a_flag()))
            .collect()
    }

    /// `true` when the pre-walk named `local` the owner of a planned set.
    pub(in super::super) fn is_candidate(&self, local: LocalId) -> bool {
        self.candidates.contains(&local)
    }

    /// `true` when `local` copies the owner of a planned set.
    pub(in super::super) fn is_alias(&self, local: LocalId) -> bool {
        self.aliases.contains(&local)
    }

    /// The owner whose value `local` names from its one store on, when a
    /// planned join covers that store.
    pub(in super::super) fn join_source(&self, local: LocalId) -> Option<LocalId> {
        self.joins.get(&local).copied()
    }

    /// `true` when `local` is the owner or an alias of a planned set.
    fn is_member(&self, local: LocalId) -> bool {
        self.candidates.contains(&local) || self.aliases.contains(&local)
    }

    /// The flag minted for the backing `value`, asked through `ledger` so a key
    /// filed before a merge still answers for the merged storage.
    fn flag_of_value(
        &self,
        value: BackingId,
        ledger: &ReleaseLedger<Backed, ReleasePlan, Withheld>,
    ) -> Option<LocalId> {
        if let Some(flag) = self.minted.get(&value) {
            return Some(*flag);
        }
        self.minted
            .iter()
            .find(|(key, _)| ledger.resolve(**key) == value)
            .map(|(_, flag)| *flag)
    }

    /// `true` when no value has a flag yet, so no statement owes one anything.
    pub(in super::super) fn is_idle(&self) -> bool {
        self.minted.is_empty()
    }

    /// Make the value `value` answer to `flag` from here on.
    pub(in super::super) fn enrol(&mut self, value: BackingId, flag: LocalId) {
        self.minted.insert(value, flag);
    }
}

impl FlagInputs<'_> {
    /// `true` when nothing else claims `member`: no withholding but one a flag
    /// answers for takes its release away. A `drop` is answered by the
    /// candidate scan, which reads where it sits.
    fn leaves_the_flag_alone(&self, member: LocalId) -> bool {
        !self
            .withheld
            .iter()
            .any(|(named, reason)| *named == member && !reason.is_answered_by_a_flag())
    }
}

impl Walker<'_> {
    /// What the declaration `decl` owes the flags, asked before it is handled.
    ///
    /// Asked of the initialiser and the type rather than of the shape the
    /// pre-walk saw: the flagged release frees the value the name holds, so the
    /// value must be storage this body obtained and the type one a release
    /// frees. The binding of an `own` parameter holds storage the caller
    /// transferred (`bindings::own_param_binding`), which this body obtained
    /// as surely as an allocation.
    pub(in super::super) fn flag_intent(&self, decl: &HirVariableDecl) -> FlagIntent {
        let local = decl.local;
        if self.drop_flags.is_alias(local) {
            return FlagIntent::Join(local);
        }
        if !self.drop_flags.is_candidate(local) {
            return FlagIntent::NoFlag;
        }
        let fresh = self.adopted_params.contains(&local)
            || decl
                .init
                .as_ref()
                .is_some_and(|init| self.stored_value_is_owned(init));
        let owns_storage = self.local_tys.get(&local).is_some_and(|ty| {
            ty.peel_nullable().is_dynamic_array() || self.owned_object_drop(ty).is_some()
        });
        match fresh && owns_storage {
            true => FlagIntent::Mint(local),
            false => FlagIntent::Withhold(local),
        }
    }

    /// Carry out `intent` once the declaration has been handled, pushing the flag
    /// declaration to `out` right behind it.
    pub(in super::super) fn settle_drop_flag(
        &mut self,
        intent: FlagIntent,
        span: Span,
        out: &mut Vec<HirStmt>,
    ) {
        match intent {
            FlagIntent::NoFlag => {}
            FlagIntent::Withhold(local) => self.withhold_moved(local),
            FlagIntent::Mint(local) => {
                self.mint_flag_or_withhold(local, span, out);
                self.enrol_if_flagged(local);
                self.settle_parting(local, span, out);
            }
            FlagIntent::Join(alias) => {
                self.join_flag_or_withhold(alias);
                self.enrol_if_flagged(alias);
                self.settle_parting(alias, span, out);
            }
        }
    }

    /// Hold the walk to every door of `local` once its declaration gave it a
    /// flag: from here on, a door the walk does not reach is a release twice.
    fn enrol_if_flagged(&mut self, local: LocalId) {
        if self.flag_of(local).is_some() {
            self.drop_flags.door_marks_mut().enrol(local);
        }
    }

    /// The declaration put `alias` on its owner's backing, so it reads that
    /// value's flag. A value without one was withheld, and the alias names the
    /// same withheld value.
    fn join_flag_or_withhold(&mut self, alias: LocalId) {
        if self.flag_of(alias).is_none() {
            self.withhold_moved(alias);
        }
    }

    /// File the release of `local` under its own name, then declare its flag.
    ///
    /// The declaration did not file one when the allocation's escape verdict
    /// says it left the frame, and that is exactly the case a flag serves: the
    /// storage leaves on some paths only. A name that does not end up holding
    /// its own release — another name reached the storage first — cannot carry a
    /// guard that frees it, so it is withheld.
    fn mint_flag_or_withhold(&mut self, local: LocalId, span: Span, out: &mut Vec<HirStmt>) {
        self.file_release_acquired(local, ReleasePlan::ByType);
        if !self.releases.holds_release(&Backed::Local(local)) {
            self.withhold_moved(local);
            return;
        }
        if self.declare_flag_of(local, span, out).is_none() {
            self.withhold_moved(local);
        }
    }

    /// Mint a flag, clear, for the value `local` reaches now and push its
    /// declaration to `out`. `None`, with nothing declared, when `local`
    /// reaches no backing: the caller then withholds the release the flag
    /// would have guarded, or that release runs unguarded.
    #[must_use = "a release with no flag minted must be withheld"]
    pub(in super::super) fn declare_flag_of(
        &mut self,
        local: LocalId,
        span: Span,
        out: &mut Vec<HirStmt>,
    ) -> Option<LocalId> {
        let value = self.releases.backing_of(&Backed::Local(local))?;
        let flag = self.declare_flag(local, FlagState::Clear, span, out);
        self.drop_flags.enrol(value, flag);
        Some(flag)
    }

    /// The flag of the value `local` reaches at this walk position, when that
    /// value has one.
    pub(in super::super) fn flag_of(&self, local: LocalId) -> Option<LocalId> {
        let value = self.releases.backing_of(&Backed::Local(local))?;
        self.drop_flags.flag_of_value(value, &self.releases)
    }

    /// Withhold `local`'s release: its moves leave nothing for this scope to
    /// free, and the walk gives a later store the release back
    /// (`bindings::hand_release`).
    pub(in super::super) fn withhold_moved(&mut self, local: LocalId) {
        let displaced = self
            .releases
            .withhold(Backed::Local(local), Withheld::MovedOut);
        self.honour(displaced);
        self.drop_scope_entry(local);
    }

    /// The statements that set the flag of each enrolled local leaving through
    /// a door on the spine of `expr`, to run ahead of the statement that holds
    /// `expr`. Every door of the spine whose node the mark covers is counted as
    /// reached ([`DepartureDoors::covered_on_spine`]); the others are marked
    /// in place (`bindings::flag_in_place`).
    pub(in super::super) fn flag_moves_before(
        &mut self,
        expr: &HirExpr,
        span: Span,
    ) -> Vec<HirStmt> {
        if self.drop_flags.is_idle() {
            return Vec::new();
        }
        let mut marks: Vec<DepartureMark> = Vec::new();
        for door in self.tables.departure_doors().covered_on_spine(expr) {
            self.drop_flags.door_marks_mut().note_reached(door);
            if let Some(mark) = self.departure_mark_of(door.local) {
                if !marks.contains(&mark) {
                    marks.push(mark);
                }
            }
        }
        marks
            .into_iter()
            .map(|mark| self.departure_mark_stmt(mark, span))
            .collect()
    }

    /// `true` when `store` assigns a local the pre-walk named a candidate, or a
    /// member parting from its set's value, so the statement walk owes it an
    /// epilogue (`bindings::flagged_stores`).
    pub(in super::super) fn store_targets_flag_candidate(&self, store: &HirExpr) -> bool {
        let HirExprKind::Assign(assign) = &store.kind else {
            return false;
        };
        matches!(
            &assign.target,
            HirLValue::Local(local)
                if self.drop_flags.is_candidate(*local) || self.drop_flags.parted().contains(*local)
        )
    }
}

#[cfg(test)]
mod tests {
    use axle_hir_core::naming;
    use axle_hir_core::verdict::LocalRole;

    use axle_hir::program::{HirFunction, HirProgram};
    use axle_hir::stmt::{HirBlock, HirElse, HirStmtKind};
    use axle_hir::visitor::{walk_hir_stmt, HirVisit};

    use super::*;
    use crate::hir_passes::memory::drop_insertion::test_support::with_walker;
    use crate::tests;
    use crate::tests::user_fn;

    /// What a flag-bearing body contains, in the order the walk meets it.
    #[derive(Default)]
    struct Shape {
        flag_declarations: Vec<(LocalId, bool)>,
        flag_stores: Vec<(LocalId, bool)>,
        guarded_releases: usize,
        unguarded_releases: usize,
    }

    /// The flag local of `f`, by its minted name.
    fn flags_of(f: &HirFunction) -> Vec<LocalId> {
        f.locals
            .iter()
            .filter(|local| local.name.starts_with("__moved$"))
            .map(|local| local.id)
            .collect()
    }

    fn is_release(stmt: &HirStmt) -> bool {
        matches!(
            stmt.kind,
            HirStmtKind::FreeArray { .. }
                | HirStmtKind::DropArray { .. }
                | HirStmtKind::DropOwnedObject { .. }
        )
    }

    fn literal_bool(expr: &HirExpr) -> Option<bool> {
        match expr.kind {
            HirExprKind::BoolLiteral(value) => Some(value),
            _ => None,
        }
    }

    impl HirVisit for Shape {
        fn visit_stmt(&mut self, stmt: &HirStmt) {
            match &stmt.kind {
                HirStmtKind::VariableDecl(decl) if decl.name.starts_with("__moved$") => {
                    let initial = decl.init.as_ref().and_then(literal_bool);
                    self.flag_declarations
                        .push((decl.local, initial.unwrap_or(true)));
                }
                HirStmtKind::Expression(expr) => {
                    if let HirExprKind::Assign(assign) = &expr.kind {
                        if let (HirLValue::Local(target), Some(value)) =
                            (&assign.target, literal_bool(&assign.value))
                        {
                            self.flag_stores.push((*target, value));
                        }
                    }
                }
                HirStmtKind::If(guard) => {
                    let releases = matches!(
                        guard.then_block.stmts.as_slice(),
                        [only] if is_release(only)
                    );
                    if releases {
                        self.guarded_releases += 1;
                        return;
                    }
                }
                _ if is_release(stmt) => self.unguarded_releases += 1,
                _ => {}
            }
            walk_hir_stmt(self, stmt);
        }
    }

    const MOVED_IN_A_BRANCH: &str = "fn sink(own xs : i64[]) : void {}
fn caller(n : i64) : i64 {
    var a : i64[] = new i64[4];
    a[0] = 1;
    if (n > 0) { sink(own a); }
    return 0;
}
";

    /// A move under a branch mints one flag, declared clear, set to `true` ahead
    /// of the move, and the release of the name sits behind it.
    #[test]
    fn test_drop_flag_is_declared_clear_set_before_the_move_and_guards_the_release() {
        let program = tests::analyze_code_uninlined(MOVED_IN_A_BRANCH);
        let f = user_fn(&program, "caller");
        let flags = flags_of(f);
        assert_eq!(flags.len(), 1, "one conditional move, one flag");
        let mut shape = Shape::default();
        shape.visit_block(&f.body);
        assert_eq!(shape.flag_declarations, vec![(flags[0], false)]);
        assert_eq!(shape.flag_stores, vec![(flags[0], true)]);
        assert!(
            shape.guarded_releases >= 1,
            "the scope-exit release reads the flag"
        );
        assert_eq!(
            shape.unguarded_releases, 0,
            "no release of the name runs without the flag"
        );
    }

    /// A move on every path of the declaring block needs no flag, and keeps no
    /// release of the name.
    #[test]
    fn test_drop_flag_is_not_minted_for_a_move_in_the_declaring_block() {
        let program = tests::analyze_code_uninlined(
            "fn sink(own xs : i64[]) : void {}
fn caller() : i64 {
    var a : i64[] = new i64[4];
    a[0] = 1;
    sink(own a);
    return 0;
}
",
        );
        let f = user_fn(&program, "caller");
        assert!(flags_of(f).is_empty());
        let mut shape = Shape::default();
        shape.visit_block(&f.body);
        assert_eq!(shape.guarded_releases + shape.unguarded_releases, 0);
    }

    /// A name no `own` call takes is released plainly: the flag exists only where
    /// a move does.
    #[test]
    fn test_drop_flag_is_not_minted_for_a_borrowed_argument() {
        let program = tests::analyze_code_uninlined(
            "fn peek(xs : i64[]) : void {}
fn caller(n : i64) : i64 {
    var a : i64[] = new i64[4];
    a[0] = 1;
    if (n > 0) { peek(a); }
    return 0;
}
",
        );
        let f = user_fn(&program, "caller");
        assert!(flags_of(f).is_empty());
    }

    /// A `drop` in a branch that leaves is a departure like a move: it sets the
    /// flag ahead of the release, and the scope exit the other path takes reads it.
    #[test]
    fn test_drop_flag_is_set_before_a_drop_in_a_branch_and_guards_the_exit() {
        let program = tests::analyze_code_uninlined(
            "fn caller(n : i64) : i64 {
    var a : i64[] = new i64[4];
    a[0] = 1;
    if (n > 0) { drop a; return 0; }
    return a[0];
}
",
        );
        let f = user_fn(&program, "caller");
        let flags = flags_of(f);
        assert_eq!(flags.len(), 1, "one conditional drop, one flag");
        let mut shape = Shape::default();
        shape.visit_block(&f.body);
        assert_eq!(shape.flag_declarations, vec![(flags[0], false)]);
        assert_eq!(shape.flag_stores, vec![(flags[0], true)]);
        assert!(
            shape.guarded_releases >= 1,
            "the scope-exit release reads the flag"
        );
    }

    /// A `drop` on every path of the declaring block is answered by the release it
    /// retracts, not by a flag.
    #[test]
    fn test_drop_flag_is_not_minted_for_a_drop_in_the_declaring_block() {
        let program = tests::analyze_code_uninlined(
            "fn caller() : i64 {
    var a : i64[] = new i64[4];
    a[0] = 1;
    drop a;
    return 0;
}
",
        );
        assert!(flags_of(user_fn(&program, "caller")).is_empty());
    }

    /// A dropped name another name copies is one value under two names, and
    /// the flag is the value's: the `drop` through either name sets it ahead of
    /// the release, and the exit the other path takes reads it.
    #[test]
    fn test_drop_flag_is_minted_for_a_value_dropped_through_an_alias() {
        for dropped in ["a", "b"] {
            let program = tests::analyze_code_uninlined(&format!(
                "fn caller(n : i64) : i64 {{
    var a : i64[] = new i64[4];
    a[0] = 1;
    let b : i64[] = a;
    if (n > 0) {{ drop {dropped}; return 0; }}
    return b[0];
}}
"
            ));
            let f = user_fn(&program, "caller");
            let flags = flags_of(f);
            assert_eq!(flags.len(), 1, "one value, one flag, dropping `{dropped}`");
            let mut shape = Shape::default();
            shape.visit_block(&f.body);
            assert_eq!(shape.flag_stores, vec![(flags[0], true)]);
            assert!(
                shape.guarded_releases >= 1,
                "the scope-exit release reads the flag, dropping `{dropped}`"
            );
        }
    }

    /// A value dropped through one of its names on some paths, then stored
    /// into through another: the old value keeps the flag the `drop` sets,
    /// and the store gives the stored name a value with a flag of its own.
    #[test]
    fn test_drop_flag_serves_a_dropped_alias_set_that_is_stored_into() {
        for dropped in ["a", "b"] {
            let program = tests::analyze_code_uninlined(&format!(
                "fn caller(n : i64) : i64 {{
    var a : i64[] = new i64[4];
    a[0] = 1;
    let b : i64[] = a;
    if (n > 0) {{ drop {dropped}; return 0; }}
    a = new i64[2];
    a[0] = 2;
    return a[0];
}}
"
            ));
            let f = user_fn(&program, "caller");
            let flags = flags_of(f);
            assert_eq!(flags.len(), 2, "one flag per value, dropping `{dropped}`");
            let mut shape = Shape::default();
            shape.visit_block(&f.body);
            assert_eq!(
                shape.flag_stores,
                vec![(flags[0], true)],
                "the drop sets the old value's flag, dropping `{dropped}`"
            );
            assert_eq!(
                shape.unguarded_releases, 1,
                "only the drop itself releases unguarded, dropping `{dropped}`"
            );
        }
    }

    /// A machine flags a dropped set that is stored into after a wait like
    /// any other body: the frame fields a store links stay off the teardown,
    /// so the flags alone order the releases.
    #[test]
    fn test_drop_flag_is_minted_for_a_dropped_set_stored_into_in_a_machine() {
        let program = emitted(&format!(
            "{LAUNCH}fn caller(n : i64) : i64 {{
    var a : i64[] = new i64[4];
    a[0] = 1;
    if (n > 0) {{ drop a; }}
    sleep(1);
    a = new i64[2];
    a[0] = 2;
    return a[0];
}}
"
        ));
        assert!(!flags_of(machine_of_caller(&program)).is_empty());
    }

    /// The entry that launches `caller`, so that a machine is cut from it.
    const LAUNCH: &str = "fn main() : i32 { return (await spawn caller(1)) as i32; }
";

    /// The program as codegen receives it: machines are cut on that path only.
    fn emitted(source: &str) -> HirProgram {
        tests::analyze_code(source).expect("the fixture compiles")
    }

    /// The machine cut from `caller`.
    fn machine_of_caller(program: &HirProgram) -> &HirFunction {
        user_fn(program, &naming::machine_clone_name("caller"))
    }

    /// The callee the parting cases below hand their value to.
    const SINK: &str = "fn sink(own xs : i64[]) : void {}
";

    /// A store under a branch gives the stored name a value of its own on some
    /// paths only. The name never leaves, so it parts from the shared value:
    /// the shared value keeps its flag, and the name declares one of its own.
    #[test]
    fn test_drop_flag_parts_a_member_stored_in_a_branch_from_the_shared_value() {
        let program = tests::analyze_code_uninlined(&format!(
            "{SINK}fn caller(n : i64) : i64 {{
    var a : i64[] = new i64[4];
    a[0] = 1;
    let b : i64[] = a;
    if (n > 1) {{ a = new i64[2]; }}
    sink(own b);
    return 0;
}}
"
        ));
        let flags = flags_of(user_fn(&program, "caller"));
        assert_eq!(flags.len(), 2, "the shared value's flag and `a`'s own");
    }

    /// The shapes a name stored into under a branch cannot part in: an exit
    /// value that may name the set, a copy made after the store, an array
    /// whose slots own storage. Each would let a release read the wrong
    /// value's flag, so the set keeps no flag and leaks.
    #[test]
    fn test_drop_flag_is_not_minted_for_a_member_stored_in_a_branch_that_cannot_part() {
        let cases = [
            (
                "an exit value names the set",
                "fn caller(n : i64) : i64[] {
    var a : i64[] = new i64[4];
    let b : i64[] = a;
    if (n > 1) { a = new i64[2]; }
    if (n > 0) { sink(own b); return new i64[1]; }
    return b;
}",
            ),
            (
                "a copy is made after the store",
                "fn caller(n : i64) : i64 {
    var a : i64[] = new i64[4];
    let b : i64[] = a;
    if (n > 1) { a = new i64[2]; }
    let d : i64[] = a;
    sink(own d);
    return b[0];
}",
            ),
            (
                "the slots own storage",
                "fn take(own xs : string[]) : void {}
fn caller(n : i64) : i64 {
    var a : string[] = new string[2];
    let b : string[] = a;
    if (n > 1) { a = new string[3]; }
    take(own b);
    return 0;
}",
            ),
        ];
        let flagged: Vec<&str> = cases
            .iter()
            .filter(|(_, body)| {
                let program = tests::analyze_code_uninlined(&format!("{SINK}{body}\n"));
                !flags_of(user_fn(&program, "caller")).is_empty()
            })
            .map(|(shape, _)| *shape)
            .collect();
        assert!(flagged.is_empty(), "flagged: {flagged:?}");
    }

    /// The flags each `if (!own) { own = true; } else { shared = true; }` of a
    /// body sets, as `(own, shared)`.
    #[derive(Default)]
    struct ValueSelected {
        marks: Vec<(LocalId, LocalId)>,
    }

    /// The flag `block` sets when it is that store alone.
    fn flag_set_by(block: &HirBlock) -> Option<LocalId> {
        let [only] = block.stmts.as_slice() else {
            return None;
        };
        let HirStmtKind::Expression(expr) = &only.kind else {
            return None;
        };
        let HirExprKind::Assign(assign) = &expr.kind else {
            return None;
        };
        let (HirLValue::Local(flag), Some(true)) = (&assign.target, literal_bool(&assign.value))
        else {
            return None;
        };
        Some(*flag)
    }

    impl HirVisit for ValueSelected {
        fn visit_stmt(&mut self, stmt: &HirStmt) {
            if let HirStmtKind::If(choice) = &stmt.kind {
                if let Some(HirElse::Block(otherwise)) = &choice.else_arm {
                    let own = flag_set_by(&choice.then_block);
                    if let (Some(own), Some(shared)) = (own, flag_set_by(otherwise)) {
                        self.marks.push((own, shared));
                    }
                }
            }
            walk_hir_stmt(self, stmt);
        }
    }

    /// A member stored into under a branch, then leaving: it parts from the
    /// shared value, and the mark where it leaves reads its own flag to set
    /// it when the member holds a value of its own, the shared value's flag
    /// otherwise.
    #[test]
    fn test_drop_flag_parted_member_departure_sets_the_flag_of_the_value_it_holds() {
        let program = tests::analyze_code_uninlined(&format!(
            "{SINK}fn caller(n : i64) : i64 {{
    var a : i64[] = new i64[4];
    var b : i64[] = a;
    b[0] = 1;
    if (n > 1) {{ a = new i64[2]; }}
    sink(own a);
    return 0;
}}
"
        ));
        let f = user_fn(&program, "caller");
        let mut selected = ValueSelected::default();
        selected.visit_block(&f.body);
        let [(own, shared)] = selected.marks[..] else {
            panic!(
                "one departure, one value-selected mark: {:?}",
                selected.marks
            );
        };
        assert_ne!(own, shared, "the member's own flag and the shared value's");
        let flags = flags_of(f);
        assert!(
            flags.contains(&own) && flags.contains(&shared),
            "both are drop flags: {flags:?}"
        );
    }

    /// How many drop flags of `f` are no departure flag: a parted member's own
    /// flag, declared set, is one.
    fn flags_not_marking_a_departure(f: &HirFunction) -> usize {
        f.locals
            .iter()
            .filter(|local| local.name.starts_with("__moved$"))
            .filter(|local| local.role == LocalRole::DropFlag)
            .count()
    }

    /// A member stored into by a statement of the owner's block, the other
    /// name handed on after it.
    fn stored_in_the_owners_block(wait: &str) -> String {
        format!(
            "{SINK}{LAUNCH}fn caller(n : i64) : i64 {{
    var a : i64[] = new i64[4];
    a[0] = 1;
    let b : i64[] = a;
{wait}    a = new i64[2];
    a[0] = 2;
    if (n > 0) {{ sink(own b); }}
    return a[0];
}}
"
        )
    }

    /// A store into a member in the owner's own block splits the shared value
    /// in a body whose frame the walk owns, and parts the member from it in a
    /// machine, where a cancel's teardown names one slot per value.
    #[test]
    fn test_drop_flag_a_member_stored_in_the_owners_block_parts_only_in_a_machine() {
        let split = tests::analyze_code_uninlined(&stored_in_the_owners_block(""));
        assert_eq!(
            flags_not_marking_a_departure(user_fn(&split, "caller")),
            0,
            "the split's flags each mark a departure"
        );
        let parted = emitted(&stored_in_the_owners_block("    sleep(1);\n"));
        assert_eq!(
            flags_not_marking_a_departure(machine_of_caller(&parted)),
            1,
            "the member's own flag, declared set"
        );
    }

    /// A machine gives a name of a shared value a second value under a
    /// flag across a wait: a member stored under a branch, or stored twice
    /// while the other name leaves.
    #[test]
    fn test_drop_flag_is_minted_for_a_second_value_in_a_machine() {
        let cases = [
            (
                "stored under a branch",
                "    if (n > 1) { a = new i64[2]; }
    sink(own b);",
            ),
            (
                "stored twice",
                "    a = new i64[2];
    a = new i64[3];
    sink(own b);",
            ),
        ];
        let unflagged: Vec<&str> = cases
            .iter()
            .filter(|(_, stores)| {
                let program = emitted(&format!(
                    "{SINK}{LAUNCH}fn caller(n : i64) : i64 {{
    var a : i64[] = new i64[4];
    a[0] = 1;
    let b : i64[] = a;
    sleep(1);
{stores}
    return a[0];
}}
"
                ));
                flags_of(machine_of_caller(&program)).is_empty()
            })
            .map(|(shape, _)| *shape)
            .collect();
        assert!(unflagged.is_empty(), "unflagged: {unflagged:?}");
    }

    /// A store after a `drop` in a branch is ordered by the flag the `drop`
    /// set: the displaced value is released behind it, and the store clears it
    /// for the value the name holds from then on.
    #[test]
    fn test_drop_flag_orders_a_store_after_a_drop_in_a_branch() {
        for store_in_the_branch in [true, false] {
            let store = "a = new i64[2];";
            let (inside, after) = match store_in_the_branch {
                true => (store, ""),
                false => ("", store),
            };
            let program = tests::analyze_code_uninlined(&format!(
                "fn caller(n : i64) : i64 {{
    var a : i64[] = new i64[4];
    a[0] = 1;
    if (n > 0) {{ drop a; {inside} }}
    {after}
    return 0;
}}
"
            ));
            let f = user_fn(&program, "caller");
            let flags = flags_of(f);
            assert_eq!(flags.len(), 1, "one value at a time, one flag");
            let mut shape = Shape::default();
            shape.visit_block(&f.body);
            assert_eq!(
                shape.flag_stores,
                vec![(flags[0], true), (flags[0], false)],
                "set by the drop, cleared by the store"
            );
            assert!(
                shape.guarded_releases >= 2,
                "the displaced value and the stored one each release behind the flag"
            );
        }
    }

    /// A buffer parked in an object built each turn of a loop, then refilled:
    /// the object's field is a door like a call argument. One flag, set where
    /// the buffer is parked and cleared by the store that refills it, and the
    /// last buffer, which no object took, released behind it at the exit.
    #[test]
    fn test_drop_flag_is_set_at_a_field_store_door_in_a_loop() {
        let program = tests::analyze_code_uninlined(
            "class Bytes {
    pub data : i8[];
    pub size : i64;
    constructor(own data : i8[], size : i64) { self.data = data; self.size = size; }
}
fn refill(n : i64) : i64 {
    var buf : i8[] = new i8[4];
    for (k of 0..n) {
        let held : Bytes = new Bytes(own buf, k);
        buf = new i8[8];
    }
    return buf.length;
}
",
        );
        let f = user_fn(&program, "refill");
        let flags = flags_of(f);
        assert_eq!(flags.len(), 1, "one value at a time, one flag");
        let mut shape = Shape::default();
        shape.visit_block(&f.body);
        assert_eq!(
            shape.flag_stores,
            vec![(flags[0], true), (flags[0], false)],
            "set where the object takes the buffer, cleared by the refill"
        );
        assert!(
            shape.guarded_releases >= 1,
            "the buffer left in the name is released behind the flag"
        );
    }

    /// The slots the backing-keyed case below names.
    const OWNER: u32 = 0;
    const ALIAS: u32 = 1;
    const FLAG: u32 = 2;

    /// A flag belongs to the value, not to a name: a second name on the
    /// backing reads it, and a store that moves the first name to a fresh
    /// backing leaves the flag with the name still reaching the old value.
    #[test]
    fn test_drop_flag_is_read_through_the_backing_a_name_reaches_now() {
        with_walker(|w| {
            let (owner, alias) = (LocalId::new(OWNER), LocalId::new(ALIAS));
            let flag = LocalId::new(FLAG);
            let value = w.releases.declare(Backed::Local(owner));
            w.drop_flags.enrol(value, flag);
            let displaced = w.releases.alias(Backed::Local(alias), Backed::Local(owner));
            w.honour(displaced);
            assert_eq!(w.flag_of(alias), Some(flag), "the alias reaches the value");
            let _ = w.releases.rebind(Backed::Local(owner));
            assert_eq!(w.flag_of(owner), None, "the stored value has no flag yet");
            assert_eq!(w.flag_of(alias), Some(flag), "the alias keeps the old one");
        });
    }

    /// A machine's binding moved on one path carries a flag like any other:
    /// the flag is a body local, which the frame rewrite lifts beside the binding.
    #[test]
    fn test_drop_flag_is_minted_for_a_binding_of_a_machine() {
        let program = emitted(&format!(
            "{SINK}{LAUNCH}fn caller(n : i64) : i64 {{
    var a : i64[] = new i64[4];
    a[0] = 1;
    sleep(1);
    if (n > 0) {{ sink(own a); }}
    return 0;
}}
"
        ));
        let flags = flags_of(machine_of_caller(&program));
        assert_eq!(flags.len(), 1, "one conditional move, one flag");
    }
}

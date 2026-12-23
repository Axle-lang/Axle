//! The one tracker of which locals name a place somebody else owns.
//!
//! `receiver_move` (a field of `self`), `launch_borrow` (a borrowed place handed
//! to a task), `borrow_escape` (a borrowed parameter leaving the call) and the
//! flow lattice's `field_aliases` (a local that is a second name for a field's
//! storage) each walk a body in source order and bind a local to the place its
//! value came from. The bookkeeping is decided here, once, and read two ways:
//!
//! | Reading | Asks | Errs toward |
//! |---|---|---|
//! | [`PlaceAliases::places`] | every place the local *may* name now | refusing: an escape through any of them is reported |
//! | [`PlaceAliases::sole_place`] | which place *every* write so far bound it to | accepting: a release through it is not charged to the field |
//!
//! The may-reading is a **set** per local. A write on a path that cannot be
//! skipped replaces it; inside a conditional region — a branch, a loop body, a
//! handler, a short-circuit operand, a match arm — the other path may still hold
//! the old places, so the write adds to the set and a rebinding to anything else
//! leaves it. A local rebound on **every** arm keeps its stale places past the
//! join, and an escape of it is refused although no path holds them. Silence
//! there would be the double free. A single place per local would also make a
//! rotation (`t = a; a = b; b = t`) hand each loop turn a different place and
//! never settle; a set only grows, so it does.
//!
//! A loop body runs again with what its previous turn bound, so
//! [`AliasWalk`] walks it until the bindings it leaves stop changing: an alias
//! bound at the end of the body is seen by a read at its start.

use std::collections::{HashMap, HashSet};

use axle_diagnostics::Span;
use axle_hir_core::ids::LocalId;

use axle_hir::expr::{ControlFlowRef, HirExpr, OperatorRef};
use axle_hir::stmt::{HirStmt, HirStmtKind};
use axle_hir::visitor::{walk_hir_expr, walk_hir_stmt, HirVisit};

use axle_sema_kernel::dataflow;
use axle_sema_kernel::dataflow::loop_cycle::{CycleVerdict, TurnBound};

use super::loop_size::LoopSize;
use crate::error::{ErrorCode, SemanticError};

/// Steps the writes of one local climb: unwritten, one place, ambiguous. A
/// chain of locals copied into one another, each bound after it is read, needs
/// one turn per link, so the bound grows with the loop and not with a fixed
/// count.
const WRITE_STEPS_PER_LOCAL: usize = 2;

/// What a visitor must undo when it leaves a construct it entered.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[must_use = "a region entered and never left leaves every later rebinding conditional"]
pub(super) enum Region {
    /// The construct runs its parts conditionally; leaving restores the depth.
    Conditional,
    /// A loop: its parts run conditionally and again on the next turn.
    Repeating,
    /// The construct runs its parts unconditionally; nothing changed.
    Straight,
}

/// Every write to one local so far, as far as the place it names goes.
#[derive(Debug, Clone, PartialEq)]
enum Writes<V> {
    /// Each write bound the local to this place.
    Sole(V),
    /// Two writes disagree, or one bound the local to something else.
    Mixed,
}

/// What the tracker knows at one point of the walk: the state a loop turn
/// starts from and hands on.
#[derive(Debug, Clone, PartialEq)]
struct Bindings<V> {
    /// The places each local may name now, without a repeat.
    current: HashMap<LocalId, Vec<V>>,
    /// Every write each local has received.
    writes: HashMap<LocalId, Writes<V>>,
}

impl<V: Clone + PartialEq> Bindings<V> {
    /// Adds `place` to what `local` may name, unless it already does.
    fn add_place(&mut self, local: LocalId, place: V) {
        let places = self.current.entry(local).or_default();
        if !places.contains(&place) {
            places.push(place);
        }
    }

    /// The bindings a refused loop walk falls back to: the entry ones with every
    /// place the walked turns bound added to its local, and every local they
    /// wrote marked [`Writes::Mixed`].
    ///
    /// Both ends err toward refusing: a local names every place any turn gave
    /// it, and no local is a sole alias, so a release through it is charged to
    /// the place.
    fn ambiguous_after(mut entry: Bindings<V>, last: Bindings<V>) -> Bindings<V> {
        for local in last.writes.keys() {
            entry.writes.insert(*local, Writes::Mixed);
        }
        for (local, places) in last.current {
            for place in places {
                entry.add_place(local, place);
            }
        }
        entry
    }
}

impl<V> Bindings<V> {
    /// Every place held across all locals, repeats counted.
    fn place_count(&self) -> usize {
        self.current.values().map(Vec::len).sum()
    }

    /// Turns a loop of `nodes` statements and expressions can keep changing
    /// these bindings. Each node rebinds at most one local, so at most `nodes`
    /// locals change; the places any of them can come to name are the ones held
    /// at entry and the ones a node names, at most `nodes + place_count`; and
    /// the writes of each add two steps (unwritten, one place, ambiguous). The
    /// sets only grow and the writes only climb, so each turn that is not the
    /// last takes one of these steps.
    fn ascent_steps(&self, nodes: usize) -> usize {
        let places = nodes.saturating_add(self.place_count());
        nodes.saturating_mul(places.saturating_add(WRITE_STEPS_PER_LOCAL))
    }
}

/// The locals bound to a place, each with what describes it.
#[derive(Debug)]
pub(super) struct PlaceAliases<V> {
    bindings: Bindings<V>,
    /// How many enclosing constructs may skip the code being visited.
    conditional_depth: u32,
}

impl<V: Clone + PartialEq> PlaceAliases<V> {
    /// No local is bound to a place yet.
    pub(super) fn new() -> Self {
        PlaceAliases {
            bindings: Bindings {
                current: HashMap::new(),
                writes: HashMap::new(),
            },
            conditional_depth: 0,
        }
    }

    /// Every place `local` may name here, in the order they were bound; empty
    /// when it names no tracked place. A check asks about each of them.
    pub(super) fn places(&self, local: LocalId) -> &[V] {
        self.bindings
            .current
            .get(&local)
            .map_or(&[], |places| places.as_slice())
    }

    /// The most places any one local may name: how many candidates a root can
    /// resolve to, which [`each_candidate`] tries in turn. At least one, so a
    /// root that is not an alias is still tried once.
    pub(super) fn widest(&self) -> usize {
        self.bindings
            .current
            .values()
            .map(Vec::len)
            .max()
            .unwrap_or(1)
            .max(1)
    }

    /// The place every write to `local` so far bound it to, `None` when it
    /// received none or two that disagree.
    pub(super) fn sole_place(&self, local: LocalId) -> Option<&V> {
        match self.bindings.writes.get(&local) {
            Some(Writes::Sole(place)) => Some(place),
            Some(Writes::Mixed) | None => None,
        }
    }

    /// Every local whose writes all bound it to one place, with that place.
    pub(super) fn sole_places(&self) -> impl Iterator<Item = (LocalId, &V)> + '_ {
        self.bindings
            .writes
            .iter()
            .filter_map(|(local, writes)| match writes {
                Writes::Sole(place) => Some((*local, place)),
                Writes::Mixed => None,
            })
    }

    /// Records what `local` is bound to now: the `places` its value may be, none
    /// for a binding to anything else.
    ///
    /// On a path that cannot be skipped the write replaces what the local named
    /// (and none clears it). Under a conditional or a loop the other path may
    /// still hold the old places, so the write only **adds**: the may-reading
    /// there grows and never shrinks, which is also what lets a loop walk settle
    /// over a finite set of places.
    pub(super) fn rebind(&mut self, local: LocalId, places: Vec<V>) {
        let writes = match (self.bindings.writes.get(&local), places.as_slice()) {
            (None, [place]) => Writes::Sole(place.clone()),
            (Some(Writes::Sole(sole)), [place]) if sole == place => Writes::Sole(place.clone()),
            _ => Writes::Mixed,
        };
        self.bindings.writes.insert(local, writes);
        match self.conditional_depth {
            0 => match places.is_empty() {
                true => {
                    self.bindings.current.remove(&local);
                }
                false => {
                    self.bindings.current.insert(local, Self::distinct(places));
                }
            },
            _ => {
                for place in places {
                    self.bindings.add_place(local, place);
                }
            }
        }
    }

    /// `places` without a repeat, in first-seen order.
    fn distinct(places: Vec<V>) -> Vec<V> {
        let mut kept: Vec<V> = Vec::with_capacity(places.len());
        for place in places {
            if !kept.contains(&place) {
                kept.push(place);
            }
        }
        kept
    }

    /// Enters `stmt`; the caller walks its parts, then hands the result back
    /// to [`Self::leave`].
    pub(super) fn enter_stmt(&mut self, stmt: &HirStmt) -> Region {
        let region = match &stmt.kind {
            HirStmtKind::While(_)
            | HirStmtKind::DoWhile(_)
            | HirStmtKind::ForLoop(_)
            | HirStmtKind::ForOf(_) => Region::Repeating,
            HirStmtKind::If(_) | HirStmtKind::TryCatch(_) => Region::Conditional,
            HirStmtKind::VariableDecl(_)
            | HirStmtKind::Expression(_)
            | HirStmtKind::Return(_)
            | HirStmtKind::Break
            | HirStmtKind::Continue
            | HirStmtKind::Throw(_)
            | HirStmtKind::Block(_)
            | HirStmtKind::LeaveTry(_)
            | HirStmtKind::Synchronized(_)
            | HirStmtKind::Defer(_)
            | HirStmtKind::SuperCall(_)
            | HirStmtKind::Free(_)
            | HirStmtKind::FreeArray { .. }
            | HirStmtKind::ReclaimSlot { .. }
            | HirStmtKind::StringFree(_)
            | HirStmtKind::MutexDestroy(_)
            | HirStmtKind::CloseStdlibHandle { .. }
            | HirStmtKind::CancelFutureHandle { .. }
            | HirStmtKind::StackDtor { .. }
            | HirStmtKind::DropOwnedObject { .. }
            | HirStmtKind::DropTraitObject { .. }
            | HirStmtKind::DropEnumPayload { .. }
            | HirStmtKind::DropArray { .. }
            | HirStmtKind::DropClosureEnv { .. }
            | HirStmtKind::ArrayFill(_)
            | HirStmtKind::ArrayCopy(_)
            | HirStmtKind::ArrayMove(_)
            | HirStmtKind::NestedItem(_)
            | HirStmtKind::Error => Region::Straight,
        };
        self.enter(region)
    }

    /// Enters `expr`; a short-circuit operand, a conditional's arm and a match
    /// arm may not run.
    pub(super) fn enter_expr(&mut self, expr: &HirExpr) -> Region {
        let branches = expr
            .as_control_flow()
            .is_some_and(|flow| !matches!(flow, ControlFlowRef::Block(_)));
        let short_circuits = matches!(expr.as_operator(), Some(OperatorRef::Logic(_)));
        let region = match branches || short_circuits {
            true => Region::Conditional,
            false => Region::Straight,
        };
        self.enter(region)
    }

    /// Leaves the construct `region` was handed back for.
    pub(super) fn leave(&mut self, region: Region) {
        match region {
            Region::Conditional | Region::Repeating => self.conditional_depth -= 1,
            Region::Straight => {}
        }
    }

    fn enter(&mut self, region: Region) -> Region {
        match region {
            Region::Conditional | Region::Repeating => self.conditional_depth += 1,
            Region::Straight => {}
        }
        region
    }
}

/// A visitor that keeps a [`PlaceAliases`] while it walks a body.
///
/// Its `visit_stmt` and `visit_expr` descend through [`Self::walk_tracked_stmt`]
/// and [`Self::walk_tracked_expr`] instead of `walk_hir_stmt` / `walk_hir_expr`,
/// so the regions are entered and left, and a loop is walked turn by turn.
pub(super) trait AliasWalk: HirVisit + Sized {
    /// What a local is bound to.
    type Place: Clone + PartialEq;

    /// The tracker the walk keeps.
    fn aliases(&mut self) -> &mut PlaceAliases<Self::Place>;

    /// The diagnostics the walk reports, `None` for a walk that reports none.
    /// A loop walked more than once reports each refusal once.
    fn diagnostics(&mut self) -> Option<&mut Vec<SemanticError>>;

    /// Walks the parts of `stmt` inside the region it opens.
    fn walk_tracked_stmt(&mut self, stmt: &HirStmt) {
        let region = self.aliases().enter_stmt(stmt);
        match region {
            Region::Repeating => self.walk_turns(stmt),
            Region::Conditional | Region::Straight => walk_hir_stmt(self, stmt),
        }
        self.aliases().leave(region);
    }

    /// Walks the parts of `expr` inside the region it opens.
    fn walk_tracked_expr(&mut self, expr: &HirExpr) {
        let region = self.aliases().enter_expr(expr);
        walk_hir_expr(self, expr);
        self.aliases().leave(region);
    }

    /// Walks a loop's parts until a turn hands the next one the bindings it
    /// started from, within the bound [`Bindings::ascent_steps`] argues.
    ///
    /// A walk that does not settle is refused, not truncated: a cut-short
    /// ascent holds fewer aliases than a path reaches, and an escape through
    /// the missing one would be accepted. The bindings fall back to the entry
    /// ones with every local the loop wrote made ambiguous
    /// ([`Bindings::ambiguous_after`]), and a walk with a sink also reports a
    /// typed internal error at the loop. The sets only grow and the writes only
    /// climb, so a walk that meets the bound means the argument is wrong, which
    /// is a compiler bug and is reported as one.
    fn walk_turns(&mut self, looping: &HirStmt) {
        let reported_before = self.diagnostics().map(|reported| reported.len());
        let entry = self.aliases().bindings.clone();
        let bound = TurnBound::for_ascent(entry.ascent_steps(LoopSize::of_stmt(looping)));
        let verdict = dataflow::loop_cycle::settle_loop_cycle(entry, bound, |turn_start| {
            self.aliases().bindings = turn_start.clone();
            walk_hir_stmt(self, looping);
            self.aliases().bindings.clone()
        });
        match verdict {
            CycleVerdict::Settled(bindings) => self.aliases().bindings = bindings,
            CycleVerdict::Unsettled(unsettled) => {
                self.aliases().bindings =
                    Bindings::ambiguous_after(unsettled.entry, unsettled.last);
                if let Some(reported) = self.diagnostics() {
                    reported.push(SemanticError::ownership_loop_unsettled(
                        "place alias",
                        unsettled.turns,
                        looping.span,
                    ));
                }
            }
        }
        if let (Some(from), Some(reported)) = (reported_before, self.diagnostics()) {
            keep_first_report_per_site(reported, from);
        }
    }
}

/// Every distinct name `resolve` yields as the candidates of a root are tried in
/// turn, `0..width` (see [`PlaceAliases::widest`]).
///
/// A field path hangs from a root that may name several places, and
/// `field_path` resolves one root name per call: each candidate index gives the
/// path through one of them. The candidate indices past the number a root
/// holds resolve to `None` and are skipped.
pub(super) fn each_candidate<T: PartialEq>(
    width: usize,
    mut resolve: impl FnMut(usize) -> Option<T>,
) -> Vec<T> {
    let mut names: Vec<T> = Vec::new();
    for candidate in 0..width {
        if let Some(name) = resolve(candidate) {
            if !names.contains(&name) {
                names.push(name);
            }
        }
    }
    names
}

/// Drops every diagnostic after `from` that repeats the code and site of an
/// earlier one after `from`: a refusal found on two turns, or through two
/// places a turn rebound, is one refusal.
fn keep_first_report_per_site(reported: &mut Vec<SemanticError>, from: usize) {
    let mut seen: HashSet<(ErrorCode, Span)> = HashSet::new();
    let mut index = 0;
    reported.retain(|error| {
        let keep = index < from || seen.insert((error.code, error.span));
        index += 1;
        keep
    });
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir_core::ids::HirNodeId;
    use axle_hir_core::ty::HirType;

    use axle_hir::expr::{HirExpr, HirExprKind};
    use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind};

    use super::*;

    const ALIAS: LocalId = LocalId::new(3);

    fn block_statement() -> HirStmt {
        HirStmt::new(
            HirStmtKind::Block(HirBlock::new(Vec::new(), Span::new(0, 1))),
            Span::new(0, 1),
        )
    }

    fn while_statement() -> HirStmt {
        let condition = HirExpr::new(
            HirNodeId::new(0),
            Span::new(0, 1),
            HirType::Bool,
            HirExprKind::BoolLiteral(true),
        );
        HirStmt::new(
            HirStmtKind::While(axle_hir::stmt::HirWhileStmt {
                condition,
                body: HirBlock::new(Vec::new(), Span::new(0, 1)),
                bounds_prechecks: Vec::new(),
                meta: Default::default(),
            }),
            Span::new(0, 1),
        )
    }

    fn place(name: &str) -> Vec<String> {
        vec![name.to_owned()]
    }

    #[test]
    fn test_place_aliases_unconditional_rebinding_clears_the_alias() {
        let mut aliases = PlaceAliases::new();
        aliases.rebind(ALIAS, place("self.store"));
        let region = aliases.enter_stmt(&block_statement());
        aliases.rebind(ALIAS, Vec::new());
        aliases.leave(region);
        assert!(aliases.places(ALIAS).is_empty());
    }

    #[test]
    fn test_place_aliases_conditional_rebinding_keeps_the_alias() {
        let mut aliases = PlaceAliases::new();
        aliases.rebind(ALIAS, place("self.store"));
        let region = aliases.enter_stmt(&while_statement());
        assert_eq!(region, Region::Repeating);
        aliases.rebind(ALIAS, Vec::new());
        aliases.leave(region);
        assert_eq!(aliases.places(ALIAS), &["self.store"]);
        aliases.rebind(ALIAS, Vec::new());
        assert!(aliases.places(ALIAS).is_empty());
    }

    #[test]
    fn test_place_aliases_straight_write_replaces_the_places() {
        let mut aliases = PlaceAliases::new();
        aliases.rebind(ALIAS, place("self.a"));
        aliases.rebind(ALIAS, place("self.b"));
        assert_eq!(aliases.places(ALIAS), &["self.b"]);
    }

    #[test]
    fn test_place_aliases_conditional_write_adds_a_place_and_keeps_the_old_one() {
        let mut aliases = PlaceAliases::new();
        aliases.rebind(ALIAS, place("self.a"));
        let region = aliases.enter_stmt(&while_statement());
        aliases.rebind(ALIAS, place("self.b"));
        aliases.rebind(ALIAS, place("self.b"));
        aliases.leave(region);
        assert_eq!(aliases.places(ALIAS), &["self.a", "self.b"]);
        assert_eq!(aliases.widest(), 2);
    }

    #[test]
    fn test_place_aliases_a_write_of_two_places_is_never_a_sole_place() {
        let mut aliases = PlaceAliases::new();
        aliases.rebind(ALIAS, vec!["self.a".to_owned(), "self.b".to_owned()]);
        assert_eq!(aliases.places(ALIAS), &["self.a", "self.b"]);
        assert!(aliases.sole_place(ALIAS).is_none());
    }

    #[test]
    fn test_each_candidate_lists_each_distinct_name_once() {
        let names = ["x", "y", "x"];
        let found = each_candidate(4, |n| names.get(n).copied());
        assert_eq!(found, vec!["x", "y"]);
    }

    #[test]
    fn test_place_aliases_sole_place_holds_while_every_write_agrees() {
        let mut aliases = PlaceAliases::new();
        aliases.rebind(ALIAS, place("h.buf"));
        aliases.rebind(ALIAS, place("h.buf"));
        assert_eq!(aliases.sole_place(ALIAS).map(String::as_str), Some("h.buf"));
    }

    #[test]
    fn test_place_aliases_sole_place_is_lost_to_a_disagreeing_write() {
        let mut aliases = PlaceAliases::new();
        aliases.rebind(ALIAS, place("h.buf"));
        let region = aliases.enter_stmt(&while_statement());
        aliases.rebind(ALIAS, Vec::new());
        aliases.leave(region);
        assert!(aliases.sole_place(ALIAS).is_none());
        aliases.rebind(ALIAS, place("h.buf"));
        assert!(aliases.sole_place(ALIAS).is_none());
        assert_eq!(aliases.sole_places().count(), 0);
    }

    #[test]
    fn test_keep_first_report_per_site_drops_a_repeat_after_the_mark() {
        let site = Span::new(4, 9);
        let earlier = SemanticError::move_out_of_receiver("self.a", site);
        let mut reported = vec![
            earlier.clone(),
            SemanticError::move_out_of_receiver("self.a", site),
            SemanticError::move_out_of_receiver("self.b", site),
        ];
        keep_first_report_per_site(&mut reported, 1);
        assert_eq!(reported.len(), 2);
        assert_eq!(reported[0].message, earlier.message);
    }
}

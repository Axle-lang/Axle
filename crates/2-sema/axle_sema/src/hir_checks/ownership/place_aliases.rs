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
//! | [`PlaceAliases::get`] | which place the local *may* name now | refusing: an escape through it is reported |
//! | [`PlaceAliases::sole_place`] | which place *every* write so far bound it to | accepting: a release through it is not charged to the field |
//!
//! The may-reading forgets a binding only on a path that cannot be skipped.
//! Inside a conditional region — a branch, a loop body, a handler, a
//! short-circuit operand, a match arm — the other path may still hold the old
//! alias, so it is kept. A local rebound on **every** arm keeps its stale alias
//! past the join, and an escape of it is refused although no path holds the
//! place. Silence there would be the double free.
//!
//! A loop body runs again with what its previous turn bound, so
//! [`AliasWalk`] walks it until the bindings it leaves stop changing: an alias
//! bound at the end of the body is seen by a read at its start.

use std::collections::{HashMap, HashSet};

use axle_diagnostics::Span;
use axle_hir::visitor::{walk_hir_expr, walk_hir_stmt, HirVisit};
use axle_hir::{ControlFlowRef, HirExpr, HirStmt, HirStmtKind, LocalId, OperatorRef};

use axle_sema_kernel::dataflow;

use crate::error::{ErrorCode, SemanticError};

/// Most turns a loop body is walked for its bindings to settle. A chain of
/// locals copied into one another, each bound after it is read, needs one turn
/// per link; past the cap the may-reading keeps what the last turn bound, so a
/// longer chain can miss an alias.
const MAX_ALIAS_TURNS: u32 = 8;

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
    /// The place each local may name now.
    current: HashMap<LocalId, V>,
    /// Every write each local has received.
    writes: HashMap<LocalId, Writes<V>>,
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

    /// What `local` may be bound to here, if it names a tracked place.
    pub(super) fn get(&self, local: LocalId) -> Option<&V> {
        self.bindings.current.get(&local)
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

    /// Records what `local` is bound to now. `None` is a binding to anything
    /// else, which clears the may-reading only on a path that cannot be
    /// skipped.
    pub(super) fn rebind(&mut self, local: LocalId, place: Option<V>) {
        let writes = match (self.bindings.writes.get(&local), &place) {
            (None, Some(place)) => Writes::Sole(place.clone()),
            (Some(Writes::Sole(sole)), Some(place)) if sole == place => Writes::Sole(place.clone()),
            (Some(_), Some(_)) | (_, None) => Writes::Mixed,
        };
        self.bindings.writes.insert(local, writes);
        match place {
            Some(place) => {
                self.bindings.current.insert(local, place);
            }
            None => {
                if self.conditional_depth == 0 {
                    self.bindings.current.remove(&local);
                }
            }
        }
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
    /// started from. The cap only widens: past it, the bindings are the last
    /// turn's, which may lack an alias but never invent one.
    fn walk_turns(&mut self, looping: &HirStmt) {
        let reported_before = self.diagnostics().map(|reported| reported.len());
        let entry = self.aliases().bindings.clone();
        let settled = dataflow::iterate_to_fixpoint(entry, MAX_ALIAS_TURNS, |turn_start| {
            self.aliases().bindings = turn_start.clone();
            walk_hir_stmt(self, looping);
            self.aliases().bindings.clone()
        });
        self.aliases().bindings = settled.widened();
        if let (Some(from), Some(reported)) = (reported_before, self.diagnostics()) {
            keep_first_report_per_site(reported, from);
        }
    }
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
    use axle_hir::{HirBlock, HirExpr, HirExprKind, HirNodeId, HirStmt, HirStmtKind, HirType};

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
            HirStmtKind::While(axle_hir::HirWhileStmt {
                condition,
                body: HirBlock::new(Vec::new(), Span::new(0, 1)),
                bounds_prechecks: Vec::new(),
                meta: Default::default(),
            }),
            Span::new(0, 1),
        )
    }

    #[test]
    fn test_place_aliases_unconditional_rebinding_clears_the_alias() {
        let mut aliases = PlaceAliases::new();
        aliases.rebind(ALIAS, Some("self.store".to_owned()));
        let region = aliases.enter_stmt(&block_statement());
        aliases.rebind(ALIAS, None);
        aliases.leave(region);
        assert!(aliases.get(ALIAS).is_none());
    }

    #[test]
    fn test_place_aliases_conditional_rebinding_keeps_the_alias() {
        let mut aliases = PlaceAliases::new();
        aliases.rebind(ALIAS, Some("self.store".to_owned()));
        let region = aliases.enter_stmt(&while_statement());
        assert_eq!(region, Region::Repeating);
        aliases.rebind(ALIAS, None);
        aliases.leave(region);
        assert_eq!(aliases.get(ALIAS).map(String::as_str), Some("self.store"));
        aliases.rebind(ALIAS, None);
        assert!(aliases.get(ALIAS).is_none());
    }

    #[test]
    fn test_place_aliases_sole_place_holds_while_every_write_agrees() {
        let mut aliases = PlaceAliases::new();
        aliases.rebind(ALIAS, Some("h.buf".to_owned()));
        aliases.rebind(ALIAS, Some("h.buf".to_owned()));
        assert_eq!(aliases.sole_place(ALIAS).map(String::as_str), Some("h.buf"));
    }

    #[test]
    fn test_place_aliases_sole_place_is_lost_to_a_disagreeing_write() {
        let mut aliases = PlaceAliases::new();
        aliases.rebind(ALIAS, Some("h.buf".to_owned()));
        let region = aliases.enter_stmt(&while_statement());
        aliases.rebind(ALIAS, None);
        aliases.leave(region);
        assert!(aliases.sole_place(ALIAS).is_none());
        aliases.rebind(ALIAS, Some("h.buf".to_owned()));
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

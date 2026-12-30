//! What a raising site evaluated ahead of a departure still owes.
//!
//! A name leaves its frame when the node that takes it runs, after every operand of
//! that node. The walk speaks for the whole statement: it takes the name's release off,
//! or sets its drop flag, ahead of the first operand. An operand that raises in between
//! would abandon a value nobody took.
//!
//! ```text
//!  let k = new Pair(own n, boom());
//!
//!      n is read ──► boom() ──► Pair takes n
//!                      │
//!                      └─ raises: n is still the frame's, and its edge releases it
//! ```
//!
//! So each such site is told apart here, and its edge says what the statement no longer
//! does: it runs the release that was taken off, or clears the flag before the guarded
//! release reads it.
//!
//! A site under a `try` of the statement itself is left out. Its handler resumes inside
//! the statement, which then takes the name all the same.
//!
//! Entry: a statement or a tail about to be walked, with the releases the walk is about
//! to take off. Exit: per raising site, the names its unwind edge still answers for.
//! A site named nowhere here keeps the statement's own answer, a leak at worst.

use std::collections::{HashMap, HashSet};
use std::mem;
use std::rc::Rc;

use axle_diagnostics::Span;
use axle_hir_core::ids::{HirNodeId, LocalId};

use axle_hir::expr::HirExpr;
use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind, HirSuperCall};
use axle_hir::visitor::{walk_hir_expr, walk_hir_stmt, HirVisit};

use axle_sema_facts::cfg::unwind;

use crate::hir_passes::memory::drop_insertion::bindings::call_moves;
use crate::hir_passes::memory::drop_insertion::bindings::departure_doors::{
    DepartureDoors, Markable,
};
use crate::hir_passes::memory::drop_insertion::bindings::drop_flags::FlagState;
use crate::hir_passes::memory::drop_insertion::bindings::split_store::DepartureMark;
use crate::hir_passes::memory::drop_insertion::ledger::scope::{CleanupEntry, ExitEdge};
use crate::hir_passes::memory::drop_insertion::walk::walker::Walker;

/// A release the walk takes off ahead of the statement its name leaves by.
#[derive(Clone, Debug)]
pub(in super::super) struct WithdrawnRelease {
    entry: CleanupEntry,
    /// The names released after it when a frame is left, which keep its place in the
    /// order: the last declared goes first.
    older: Rc<HashSet<LocalId>>,
}

impl WithdrawnRelease {
    /// Put the release back among `entries`, listed in the order an exit runs them.
    fn put_back(&self, entries: &mut Vec<CleanupEntry>) {
        let place = entries
            .iter()
            .position(|entry| entry.releases_one_of(&self.older))
            .unwrap_or(entries.len());
        entries.insert(place, self.entry.clone());
    }
}

/// The names one raising site still answers for, each once.
#[derive(Clone, Debug, Default)]
struct SiteOwes {
    withdrawn: Vec<WithdrawnRelease>,
    /// The drop flags the statement sets before the value has left.
    flags: Vec<LocalId>,
}

impl SiteOwes {
    fn owe_release(&mut self, release: &WithdrawnRelease) {
        let named = release.entry.released_local();
        let owed = &self.withdrawn;
        if !owed
            .iter()
            .any(|other| other.entry.released_local() == named)
        {
            self.withdrawn.push(release.clone());
        }
    }

    fn owe_flag(&mut self, flag: LocalId) {
        if !self.flags.contains(&flag) {
            self.flags.push(flag);
        }
    }
}

/// The names each raising site of a body still answers for.
#[derive(Debug, Default)]
pub(in super::super) struct StillOwned {
    sites: HashMap<HirNodeId, SiteOwes>,
}

impl StillOwned {
    /// Put back among `entries` the releases taken off ahead of `site`.
    pub(in super::super) fn put_back_at(&self, site: HirNodeId, entries: &mut Vec<CleanupEntry>) {
        let owed = self.sites.get(&site).into_iter();
        for release in owed.flat_map(|owes| &owes.withdrawn) {
            release.put_back(entries);
        }
    }

    /// The flags set too early for `site`.
    pub(in super::super) fn flags_to_clear_at(&self, site: HirNodeId) -> Vec<LocalId> {
        let owes = self.sites.get(&site);
        owes.map(|owes| owes.flags.clone()).unwrap_or_default()
    }
}

/// One raising site that runs before `name` is taken.
#[derive(Clone, Copy, Debug)]
struct AheadOfTaking {
    site: HirNodeId,
    name: LocalId,
}

/// The walk over one statement, nested blocks excluded: each is a list of statements the
/// block walk asks about in turn.
struct TakingScan<'a> {
    doors: DepartureDoors<'a>,
    /// The names whose release the statement takes off.
    leaving: &'a HashSet<LocalId>,
    /// In the order met, since the edges are written in it.
    found: Vec<AheadOfTaking>,
    position: ExprPosition,
}

/// Where the expression being visited stands in its statement.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ExprPosition {
    /// The statement evaluates it by itself.
    Outermost,
    /// It is part of another expression.
    Nested,
}

impl<'a> TakingScan<'a> {
    fn new(doors: DepartureDoors<'a>, leaving: &'a HashSet<LocalId>) -> Self {
        Self {
            doors,
            leaving,
            found: Vec::new(),
            position: ExprPosition::Outermost,
        }
    }

    /// The names `node` takes when it runs: those that pass one of its doors, and the
    /// leaving ones the literal it builds holds.
    fn taken_by(&self, node: &HirExpr) -> Vec<LocalId> {
        let doors = self.doors.at(node).into_iter();
        let through_doors = doors
            .filter(|door| door.markable() == Markable::InPlace)
            .map(|door| door.local);
        let held = node.values_put_in_place().into_iter();
        let into_a_literal = held.filter_map(|value| self.leaving_name(value));
        through_doors.chain(into_a_literal).collect()
    }

    /// The name `value` reads, when the statement takes its release off.
    fn leaving_name(&self, value: &HirExpr) -> Option<LocalId> {
        let local = value.reads_local_under_casts()?;
        self.leaving.contains(&local).then_some(local)
    }

    fn note(&mut self, sites: &[HirNodeId], names: &[LocalId]) {
        for site in sites {
            let ahead = names.iter().map(|name| AheadOfTaking {
                site: *site,
                name: *name,
            });
            self.found.extend(ahead);
        }
    }

    /// The operands of a node run before it: `new Pair(own n, boom())`.
    fn note_operands(&mut self, node: &HirExpr) {
        let names = self.taken_by(node);
        if !names.is_empty() {
            self.note(&RaisingSites::under(node), &names);
        }
    }

    /// So do the arguments of a `super(…)`, a statement: `super(own n, boom())`.
    fn note_super(&mut self, call: &HirSuperCall) {
        let given = call.args.iter().flat_map(HirExpr::values_put_in_place);
        let names: Vec<LocalId> = given.filter_map(|value| self.leaving_name(value)).collect();
        if !names.is_empty() {
            self.note(&RaisingSites::among(&call.args), &names);
        }
    }

    /// So does every node of the spine before it: `boom() + eat(own n)`.
    fn note_spine(&mut self, expr: &HirExpr) {
        let mut nodes = Vec::new();
        call_moves::for_each_spine_node(expr, &mut |node| {
            nodes.push((RaisingSites::at(node), self.taken_by(node)));
        });

        let mut ran = Vec::new();
        for (site, names) in nodes {
            self.note(&ran, &names);
            ran.extend(site);
        }
    }
}

impl HirVisit for TakingScan<'_> {
    fn visit_block(&mut self, _block: &HirBlock) {}

    fn visit_stmt(&mut self, stmt: &HirStmt) {
        if let HirStmtKind::SuperCall(call) = &stmt.kind {
            self.note_super(call);
        }
        walk_hir_stmt(self, stmt);
    }

    fn visit_expr(&mut self, expr: &HirExpr) {
        let position = mem::replace(&mut self.position, ExprPosition::Nested);
        if position == ExprPosition::Outermost {
            self.note_spine(expr);
        }
        self.note_operands(expr);
        walk_hir_expr(self, expr);
        self.position = position;
    }
}

/// The raising sites an expression runs, but for those a handler of its own may receive.
#[derive(Default)]
struct RaisingSites {
    ids: Vec<HirNodeId>,
}

impl RaisingSites {
    /// The site `node` itself is, its operands aside. An id several nodes share is none: it
    /// would hand one's answer to the others.
    fn at(node: &HirExpr) -> Option<HirNodeId> {
        let raises = unwind::carries_unwind_edge(node) && node.id.names_one_node();
        raises.then_some(node.id)
    }

    /// The sites among the operands of `node`, itself excluded.
    fn under(node: &HirExpr) -> Vec<HirNodeId> {
        let mut sites = Self::default();
        walk_hir_expr(&mut sites, node);
        sites.ids
    }

    /// The sites `values` run.
    fn among(values: &[HirExpr]) -> Vec<HirNodeId> {
        let mut sites = Self::default();
        for value in values {
            sites.visit_expr(value);
        }
        sites.ids
    }
}

impl HirVisit for RaisingSites {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        // A deferred body runs at the exits, whatever the statement has taken by then.
        let resumes_or_runs_late =
            matches!(stmt.kind, HirStmtKind::TryCatch(_) | HirStmtKind::Defer(_));
        if !resumes_or_runs_late {
            walk_hir_stmt(self, stmt);
        }
    }

    fn visit_expr(&mut self, expr: &HirExpr) {
        self.ids.extend(Self::at(expr));
        walk_hir_expr(self, expr);
    }
}

impl Walker<'_> {
    /// Note what the raising sites of `stmt` still owe, `leaving` being the names whose
    /// release is about to be taken off. Asked before it is.
    pub(in super::super) fn note_still_owned_in_stmt(
        &mut self,
        stmt: &HirStmt,
        leaving: &[LocalId],
    ) {
        self.note_still_owned(leaving, |scan| scan.visit_stmt(stmt));
    }

    /// [`Self::note_still_owned_in_stmt`] for a block's tail.
    pub(in super::super) fn note_still_owned_in_tail(
        &mut self,
        tail: &HirExpr,
        leaving: &[LocalId],
    ) {
        self.note_still_owned(leaving, |scan| scan.visit_expr(tail));
    }

    fn note_still_owned(&mut self, leaving: &[LocalId], visit: impl FnOnce(&mut TakingScan<'_>)) {
        if leaving.is_empty() && self.drop_flags.is_idle() {
            return;
        }
        let names: HashSet<LocalId> = leaving.iter().copied().collect();
        let mut scan = TakingScan::new(self.departure_doors(), &names);
        visit(&mut scan);
        let found = mem::take(&mut scan.found);

        let withdrawn: HashMap<LocalId, WithdrawnRelease> = names
            .iter()
            .filter_map(|name| Some((*name, self.release_to_withdraw(*name)?)))
            .collect();
        let mut sites: HashMap<HirNodeId, SiteOwes> = HashMap::new();
        for AheadOfTaking { site, name } in found {
            let owes = sites.entry(site).or_default();
            match withdrawn.get(&name) {
                Some(release) => owes.owe_release(release),
                None => {
                    if let Some(flag) = self.flag_set_ahead_of(name) {
                        owes.owe_flag(flag);
                    }
                }
            }
        }
        self.still_owned.sites.extend(sites);
    }

    /// The release of `local`, when a raise runs it.
    fn release_to_withdraw(&self, local: LocalId) -> Option<WithdrawnRelease> {
        let releases_it = |entry: &&CleanupEntry| entry.released_local() == Some(local);
        let entry = self.exits.entries().find(releases_it)?;
        if !entry.exit_paths().runs_on(ExitEdge::Raising) {
            return None;
        }
        let older = self
            .exits
            .entries()
            .take_while(|entry| !releases_it(entry))
            .filter_map(CleanupEntry::released_local);
        Some(WithdrawnRelease {
            entry: entry.clone(),
            older: Rc::new(older.collect()),
        })
    }

    /// The flag a departure of `local` sets, when clearing it says the value is the
    /// frame's again.
    ///
    /// Not for a member that parts from its set: its mark chose between two flags, and
    /// which one it set is lost. Not in a coroutine: the value was moved out of its slot
    /// when the flag was set, and the release behind the flag reads the slot. Both leak.
    fn flag_set_ahead_of(&self, local: LocalId) -> Option<LocalId> {
        if self.machine.is_machine() {
            return None;
        }
        match self.departure_mark_of(local)? {
            DepartureMark::Flag(flag) => Some(flag),
            DepartureMark::ValueSelected { .. } => None,
        }
    }

    /// The statements that tell the edge of `site` which values have not left yet.
    pub(in super::super) fn clear_flags_set_ahead_of(
        &mut self,
        site: HirNodeId,
        span: Span,
    ) -> Vec<HirStmt> {
        self.still_owned
            .flags_to_clear_at(site)
            .into_iter()
            .map(|flag| self.flag_assignment(flag, FlagState::Clear, span))
            .collect()
    }
}

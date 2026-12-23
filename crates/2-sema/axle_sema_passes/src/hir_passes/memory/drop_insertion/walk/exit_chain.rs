//! What one exit runs ahead of its terminator, and the statements it becomes.
//!
//! An exit releases what the frames it leaves still own, runs the deferred
//! bodies registered in them, and runs the `finally` of each `try` it crosses.
//! [`ExitChain`] is that list; [`Walker::leave`] writes it.
//!
//! What runs after the exit is out of a `try` sits in a
//! [`HirStmtKind::LeaveTry`], so what it raises goes to the `try` around and
//! never back into the one being left:
//!
//! ```text
//!  return x        [releases of the try body]
//!   in a try  ──►  LeaveTry { [finally] [releases around the try] return x }
//! ```
//!
//! The terminator is the innermost statement, and the releases around a `try`
//! follow its `finally`, which may still read what they free.
//!
//! Entry: steps read off the exit frames, innermost first. Exit: the statements
//! of the exit, with the walk where it was, ready for the code that follows.

use std::collections::HashSet;
use std::ops::ControlFlow;
use std::vec;

use axle_diagnostics::Span;
use axle_hir_core::ids::LocalId;

use axle_hir::build;
use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind};

use axle_sema_ownership::exits::Step;

use super::walker::Walker;
use crate::hir_passes::memory::drop_insertion::ledger::scope::{CleanupEntry, ExitEdge};
use crate::hir_passes::memory::drop_insertion::unwind::unwind_reach::TryFrame;

/// One step of an exit out of a body.
pub(in super::super) type ExitStep = Step<CleanupEntry, TryFrame>;

/// What one exit runs ahead of its terminator, in the order it runs.
#[derive(Debug, Default)]
pub(in super::super) struct ExitChain {
    steps: Vec<ExitStep>,
    /// The bindings this exit leaves alive for the value it carries.
    spared: HashSet<LocalId>,
    edge: ExitEdge,
}

impl ExitChain {
    /// The steps that run on `edge` and leave every binding of `spared` alive.
    ///
    /// A deferred body and a `finally` always run: they are source the user
    /// wrote for this exit, and what the exit value aliases says nothing about
    /// them. A `try` is left explicitly only ahead of such source: a release
    /// raises nothing, so where it sits against a `try` cannot be told.
    pub(in super::super) fn sparing(
        steps: Vec<ExitStep>,
        spared: &HashSet<LocalId>,
        edge: ExitEdge,
    ) -> Self {
        let mut steps: Vec<ExitStep> = steps
            .into_iter()
            .filter(|step| match step {
                Step::Run(entry) => {
                    entry.exit_paths().runs_on(edge) && !entry.releases_one_of(spared)
                }
                Step::LeaveHandler(_) => true,
            })
            .collect();
        if let Some(leaving) = steps.iter().position(always_leaves) {
            steps.truncate(leaving + 1);
        }
        let after_user_code = steps
            .iter()
            .rposition(runs_user_code)
            .map_or(0, |at| at + 1);
        let releases_only = steps.split_off(after_user_code);
        steps.extend(
            releases_only
                .into_iter()
                .filter(|step| matches!(step, Step::Run(_))),
        );
        Self {
            steps,
            spared: spared.clone(),
            edge,
        }
    }

    /// What a raising site runs on its own edge, from the entries it releases.
    pub(super) fn raising(released: Vec<CleanupEntry>, spared: &HashSet<LocalId>) -> Self {
        let steps = released.into_iter().map(Step::Run).collect();
        Self::sparing(steps, spared, ExitEdge::Raising)
    }

    /// Leave `carried` alive too: the terminator hands it out.
    pub(super) fn carry(&mut self, carried: LocalId) {
        self.spared.insert(carried);
    }

    /// `true` when the exit has nothing to run ahead of its terminator.
    pub(super) fn is_empty(&self) -> bool {
        self.steps.is_empty()
    }

    /// Whether this chain has already released what `entry` releases.
    ///
    /// A deferred body is never counted: one in the chain forces the value
    /// first, so no edge is ever stamped past it.
    pub(super) fn has_run(&self, entry: &CleanupEntry) -> bool {
        entry.released_local().is_some_and(|local| {
            self.entries()
                .any(|ran| ran.released_local() == Some(local))
        })
    }

    /// Whether source the user wrote, a deferred body or a `finally`, is part of
    /// this chain.
    pub(super) fn runs_user_code(&self) -> bool {
        self.steps.iter().any(runs_user_code)
    }

    /// The entries the chain runs, whichever `try` they sit in.
    pub(in super::super) fn entries(&self) -> impl Iterator<Item = &CleanupEntry> {
        self.steps.iter().filter_map(|step| match step {
            Step::Run(entry) => Some(entry),
            Step::LeaveHandler(_) => None,
        })
    }
}

fn runs_user_code(step: &ExitStep) -> bool {
    match step {
        Step::Run(entry) => entry.is_deferred_body(),
        Step::LeaveHandler(left) => left.finally.is_some(),
    }
}

/// `true` for user code no path runs to its end: it is itself the exit, and
/// what the chain held after it is reached by nothing.
fn always_leaves(step: &ExitStep) -> bool {
    match step {
        Step::Run(CleanupEntry::Defer(body)) => body.leaves_join(),
        Step::Run(
            CleanupEntry::Release(_)
            | CleanupEntry::ReleaseAfterTasks(_)
            | CleanupEntry::ReleaseOnRaise(_)
            | CleanupEntry::ReleaseWrittenField(_),
        ) => false,
        Step::LeaveHandler(left) => left.finally.as_ref().is_some_and(|f| f.leaves_join()),
    }
}

/// An exit half written: the steps left, and what it passed without running.
struct Leaving {
    steps: vec::IntoIter<ExitStep>,
    spared: HashSet<LocalId>,
    edge: ExitEdge,
    /// What the exit passed and left alive, for the value it carries or because
    /// only a raise releases it. User code that raises or leaves by itself
    /// abandons that value, and owes these.
    passed_over: Vec<CleanupEntry>,
    /// Where the exit goes; `None` where control falls out of the block.
    terminator: Option<HirStmtKind>,
    span: Span,
}

impl Leaving {
    fn new(chain: ExitChain, terminator: Option<HirStmtKind>, span: Span) -> Self {
        Self {
            steps: chain.steps.into_iter(),
            spared: chain.spared,
            edge: chain.edge,
            passed_over: Vec::new(),
            terminator,
            span,
        }
    }

    /// Whether the exit leaves alive an entry a raise would release.
    fn passes_over(&self, entry: &CleanupEntry) -> bool {
        let runs = entry.exit_paths();
        runs.runs_on(ExitEdge::Raising)
            && (entry.releases_one_of(&self.spared) || !runs.runs_on(self.edge))
    }
}

impl Walker<'_> {
    /// Write the exit that runs `chain` and ends in `terminator`, and go on with
    /// the walk from where the exit was taken: the code after it runs on the
    /// paths that did not take it.
    pub(super) fn leave(
        &mut self,
        chain: ExitChain,
        terminator: HirStmtKind,
        span: Span,
        out: &mut Vec<HirStmt>,
    ) {
        let taken_at = chain.runs_user_code().then(|| self.walk_point());
        self.run_out(chain, Some(terminator), span, out);
        if let Some(point) = taken_at {
            self.resume_at(point);
        }
    }

    /// Write what `chain` runs where control falls out of the innermost block:
    /// the code after the block runs next, with what the chain left behind.
    pub(super) fn fall_out(&mut self, chain: ExitChain, span: Span, out: &mut Vec<HirStmt>) {
        self.run_out(chain, None, span, out);
    }

    /// The statements a raising site's edge replays for `chain`.
    pub(super) fn replayed(&mut self, chain: ExitChain, span: Span) -> Vec<HirStmt> {
        let taken_at = chain.runs_user_code().then(|| self.walk_point());
        let mut out = Vec::new();
        self.run_out(chain, None, span, &mut out);
        if let Some(point) = taken_at {
            self.resume_at(point);
        }
        out
    }

    fn run_out(
        &mut self,
        chain: ExitChain,
        terminator: Option<HirStmtKind>,
        span: Span,
        out: &mut Vec<HirStmt>,
    ) {
        self.mark_release_order(chain.entries());
        self.run_steps(Leaving::new(chain, terminator, span), out);
    }

    /// Write the steps left, then the terminator.
    fn run_steps(&mut self, mut leaving: Leaving, out: &mut Vec<HirStmt>) {
        while let Some(step) = leaving.steps.next() {
            match step {
                Step::Run(entry) => {
                    if self.run_entry(entry, &mut leaving, out).is_break() {
                        return;
                    }
                }
                Step::LeaveHandler(left) => {
                    self.run_outside(left, leaving, out);
                    return;
                }
            }
        }
        let span = leaving.span;
        out.extend(leaving.terminator.map(|kind| HirStmt::new(kind, span)));
    }

    /// Write one entry. `Break` when it is user code that leaves by itself.
    fn run_entry(
        &mut self,
        entry: CleanupEntry,
        leaving: &mut Leaving,
        out: &mut Vec<HirStmt>,
    ) -> ControlFlow<()> {
        match entry {
            CleanupEntry::Release(local)
            | CleanupEntry::ReleaseAfterTasks(local)
            | CleanupEntry::ReleaseOnRaise(local) => {
                let dec = self.mk_dec_stmt(local, leaving.span);
                // The one door every exit, jump and unwind edge emits a release
                // through, so a name handed on some paths reads its flag at all
                // of them.
                out.push(self.guarded_by_drop_flag(local, dec, leaving.span));
                ControlFlow::Continue(())
            }
            CleanupEntry::ReleaseWrittenField(mut release) => {
                // One template, one copy per unwind edge: each copy takes fresh
                // node ids so a fact keyed by `HirNodeId` names one statement.
                for stmt in &mut release {
                    build::refresh_stmt_ids(stmt, self.ids);
                }
                out.extend(release);
                ControlFlow::Continue(())
            }
            CleanupEntry::Defer(body) => {
                self.pass_to(leaving, |step| {
                    matches!(step, Step::Run(CleanupEntry::Defer(_)))
                });
                let span = body.span;
                let deferred = HirBlock::new(vec![*body], span);
                let copy = self.cleanup_copy(deferred, &leaving.passed_over);
                let leaves = copy.leaves_join();
                out.extend(copy.stmts);
                match leaves {
                    true => ControlFlow::Break(()),
                    false => ControlFlow::Continue(()),
                }
            }
        }
    }

    /// Write the rest of the exit outside the `try` it is out of: that `try`'s
    /// `finally` first, then the steps left and the terminator.
    fn run_outside(&mut self, left: TryFrame, mut leaving: Leaving, out: &mut Vec<HirStmt>) {
        let span = leaving.span;
        self.pass_to(&mut leaving, |step| matches!(step, Step::LeaveHandler(_)));
        let mut outside = Vec::new();
        let finally = left
            .finally
            .map(|block| self.cleanup_copy(HirBlock::clone(&block), &leaving.passed_over));
        let leaves = finally.as_ref().is_some_and(HirBlock::leaves_join);
        outside.extend(finally.map(|copy| HirStmt::new(HirStmtKind::Block(copy), span)));
        if !leaves {
            self.run_steps(leaving, &mut outside);
        }
        let outside = HirBlock::new(outside, span);
        out.push(HirStmt::new(HirStmtKind::LeaveTry(outside), span));
    }

    /// Take the walk out to the step `reached` names, so the user code written
    /// next is walked with what the exit still owes and nothing more.
    fn pass_to(&mut self, leaving: &mut Leaving, reached: impl Fn(&ExitStep) -> bool) {
        for step in self.exits.step_out_to(reached) {
            if let Step::Run(entry) = step {
                if leaving.passes_over(&entry) {
                    leaving.passed_over.push(entry);
                }
            }
        }
    }
}

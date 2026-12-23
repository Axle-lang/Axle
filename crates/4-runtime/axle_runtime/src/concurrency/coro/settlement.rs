//! What becomes of a machine the round resumed: its row filed, its result sent
//! home, or what a cancel left behind released.
//!
//! Entry: the outcomes of one pass of [`crate::coro_round`], whose rows are
//! still marked running. Exit: every row settled under one table borrow, and a
//! [`Settled`] naming what must wait until the table is let go.

use core::mem;

use crate::coro::types::{CoroFrame, CoroOrigin, Listing, OwedWake, ResultDrop};
use crate::coro::{CoroTask, StashedException};
use crate::handle_bind::{HandleOwner, RunOrigin};
use crate::inbox::{self, Loan};
use crate::resume_cells::{NO_DEPENDENCY, PARKED_ON_WAIT_LIST};
use crate::task_table::{TaskEntry, TaskTable};
use crate::thread::file_into_tasks;
use crate::{carrier_registry, loan, wait};

/// One resumed coroutine's settlement, computed with the table released
/// during the resume loop and applied once the whole pass is drained. Both
/// completion paths (raised exception, `ASYNC_STATE_DONE`) collapse to the same
/// `Done` shape; the not-yet-finished path carries only the dependency the
/// re-entry guard recorded.
pub(crate) enum ResumeOutcome {
    /// The machine finished — its frame has already been torn down here
    /// (before the settle phase), so only the table update remains.
    Done {
        result: i64,
        exception: Option<StashedException>,
        result_drop: ResultDrop,
    },
    /// A sibling cancelled this machine earlier in the batch, before the round
    /// reached it: it was never resumed, and its frame is still whole in its row.
    Cancelled,
    /// The machine yielded without finishing: `park_dep` is the dependency
    /// the re-entry guard found pending (`0` = none, stays runnable).
    Yielded { park_dep: i64, state: StateWord },
}

/// Whether a yielded machine's state word moved across its resume.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum StateWord {
    Advanced,
    Unchanged,
}

impl ResumeOutcome {
    /// Whether a cancel that reached machine `id` while the round held it must
    /// give it up rather than stop it: a `spawn` made it, it yielded parked on
    /// a wait list or holding a primitive, or — never resumed in this pass — its
    /// row says it may be registered on one. A finished machine owns nothing a
    /// teardown would lose.
    fn cannot_be_stopped(&self, table: &TaskTable, id: i64) -> bool {
        match self {
            Self::Done { .. } => false,
            Self::Yielded { park_dep, .. } => {
                *park_dep == PARKED_ON_WAIT_LIST
                    || wait::coroutine_holds_a_primitive(id)
                    || table.coro_origin(id).is_some_and(CoroOrigin::is_spawned)
            }
            Self::Cancelled => table.cannot_be_stopped(id),
        }
    }

    /// Drop the holds count of a machine that finished, whichever way its row
    /// is then filed or torn down ([`wait::forget_coroutine_holds`]).
    fn forget_holds_once_finished(&self, id: i64) {
        match self {
            Self::Done { .. } => wait::forget_coroutine_holds(id),
            Self::Yielded { .. } | Self::Cancelled => {}
        }
    }

    /// Count a spawned machine that finished off this carrier's load, which
    /// counted it in when it left the injector.
    fn count_finished_launch(&self, table: &TaskTable, id: i64) {
        let spawned = table.coro_origin(id).is_some_and(CoroOrigin::is_spawned);
        match (self, spawned) {
            (Self::Done { .. }, true) => carrier_registry::note_finished(),
            (Self::Done { .. }, false) | (Self::Yielded { .. } | Self::Cancelled, _) => {}
        }
    }

    /// Whether the resume counts toward the round's progress signal.
    pub(crate) fn made_progress(&self) -> bool {
        match self {
            Self::Done { .. } | Self::Cancelled => true,
            Self::Yielded { state, .. } => *state == StateWord::Advanced,
        }
    }
}

/// Whether settling a pass looks for rows a cancel marked meanwhile.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum CancelCheck {
    /// A cancel request landed during the pass: every row is asked.
    Check,
    /// No cancel request landed: no row can carry one.
    Skip,
}

impl CancelCheck {
    /// `Check` when the pass saw its cancel counter move.
    pub(crate) fn when_observed(observed: bool) -> Self {
        match observed {
            true => Self::Check,
            false => Self::Skip,
        }
    }
}

/// What a settled pass leaves to do once the table is let go.
#[derive(Default)]
#[must_use = "a dropped settlement leaks cancelled frames and strands the owners of lent results"]
pub(crate) struct Settled {
    /// What the rows a cancel removed still own.
    cancelled: Vec<CancelledRelease>,
    /// The results of coroutines this carrier ran for another thread, each with
    /// the owner it goes home to.
    lent: Vec<(HandleOwner, Loan)>,
}

impl Settled {
    /// Whether a cancel took a row off the table, which woke its waiters.
    pub(crate) fn removed_a_row(&self) -> bool {
        !self.cancelled.is_empty()
    }

    /// Release the cancelled rows and post the lent results home. Run with the
    /// table released: a destructor may enter the runtime.
    pub(crate) fn conclude(self) {
        for gone in self.cancelled {
            gone.release();
        }
        for (owner, loan) in self.lent {
            loan::post_completed(owner, loan);
        }
    }
}

/// File a pass's outcomes under one table borrow. A row a cancel marked while
/// the round held it leaves the table instead of being filed: what it would
/// have become has no awaiter any more.
pub(crate) fn settle_pass(
    outcomes: Vec<(i64, ResumeOutcome)>,
    cancel_check: CancelCheck,
) -> Settled {
    let mut settled = Settled::default();
    file_into_tasks(|table| {
        for (id, outcome) in outcomes {
            outcome.forget_holds_once_finished(id);
            outcome.count_finished_launch(table, id);
            if cancel_check == CancelCheck::Check
                && matches!(table.get(&id), Some(TaskEntry::Coro(c)) if c.cancel_requested)
            {
                if outcome.cannot_be_stopped(table, id) {
                    settled.lent.extend(give_up(table, id, outcome));
                    continue;
                }
                // The check above matched this row as a coroutine's.
                if let Some(TaskEntry::Coro(task)) = table.remove(&id) {
                    settled.cancelled.push(CancelledRelease::of(task, outcome));
                }
                continue;
            }
            settled.lent.extend(file_outcome(table, id, outcome));
        }
    });
    settled
}

/// File a machine whose cancel must give it up rather than stop it, then
/// abandon it: it runs to its end with nobody waiting, like a task. Answers as
/// [`file_outcome`] does.
fn give_up(table: &mut TaskTable, id: i64, outcome: ResumeOutcome) -> Option<(HandleOwner, Loan)> {
    if let Some(TaskEntry::Coro(c)) = table.get_mut(&id) {
        c.cancel_requested = false;
    }
    let lent = match outcome {
        // Taken for this pass and never resumed: back to the queue it left.
        ResumeOutcome::Cancelled => {
            if let Some(TaskEntry::Coro(c)) = table.get_mut(&id) {
                c.running = false;
            }
            table.mark_runnable(id);
            None
        }
        ResumeOutcome::Done { .. } | ResumeOutcome::Yielded { .. } => {
            file_outcome(table, id, outcome)
        }
    };
    table.abandon(id);
    lent
}

/// File one outcome whose row carries no cancel request. Answers the result to
/// post home when the coroutine was another thread's: a `Done` row left here
/// would answer a consume this carrier never issues while the owner waits on
/// one that never comes.
#[must_use]
fn file_outcome(
    table: &mut TaskTable,
    id: i64,
    outcome: ResumeOutcome,
) -> Option<(HandleOwner, Loan)> {
    match outcome {
        ResumeOutcome::Done {
            result,
            exception,
            result_drop,
        } => match table.coro_origin(id) {
            Some(CoroOrigin::Spawned(RunOrigin::Borrowed(owner))) => {
                table.remove(&id);
                let loan = Loan::Completed {
                    handle: id,
                    result,
                    exception,
                    result_drop,
                };
                Some((owner, loan))
            }
            Some(CoroOrigin::Spawned(RunOrigin::Owned) | CoroOrigin::Called) | None => {
                table.insert_done(id, result, exception, result_drop);
                None
            }
        },
        // Reached only for a request, which the caller has already taken off
        // the table.
        ResumeOutcome::Cancelled => None,
        ResumeOutcome::Yielded { park_dep, .. } => {
            file_yield(table, id, park_dep);
            None
        }
    }
}

/// File a machine that yielded: parked on the dependency its re-entry guard
/// found pending, on the wait list its resume registered it on, or runnable
/// when it advanced with nothing to wait for. A wake that reached the row while
/// it ran makes it runnable whatever it answered.
fn file_yield(table: &mut TaskTable, id: i64, park_dep: i64) {
    let Some(TaskEntry::Coro(c)) = table.get_mut(&id) else {
        return;
    };
    c.running = false;
    c.listing = match (park_dep, mem::replace(&mut c.listing, Listing::Unlisted)) {
        (PARKED_ON_WAIT_LIST, listed @ Listing::Listed { .. }) => listed,
        (PARKED_ON_WAIT_LIST, Listing::Unlisted) => Listing::Listed {
            _counted: inbox::current_inbox().waiting(),
        },
        (_, Listing::Listed { .. } | Listing::Unlisted) => Listing::Unlisted,
    };
    match (mem::replace(&mut c.owed_wake, OwedWake::None), park_dep) {
        (OwedWake::WhileRunning, _) | (OwedWake::None, NO_DEPENDENCY) => table.mark_runnable(id),
        (OwedWake::None, PARKED_ON_WAIT_LIST) => {}
        (OwedWake::None, dep) => table.park(id, dep),
    }
}

/// What a cancelled machine still owns, to be released once the table is let go.
enum CancelledRelease {
    /// Its frame is whole: it yielded, or it was never resumed.
    Frame(CoroFrame),
    /// It finished in the resume that took the request: the frame is already
    /// torn down, and the result and the throw it captured have no awaiter.
    Finished {
        result: i64,
        exception: Option<StashedException>,
        result_drop: ResultDrop,
    },
}

impl CancelledRelease {
    /// What the round was about to file for `outcome`, given the coroutine's
    /// removed row `task`.
    fn of(task: CoroTask, outcome: ResumeOutcome) -> Self {
        match outcome {
            ResumeOutcome::Done {
                result,
                exception,
                result_drop,
            } => Self::Finished {
                result,
                exception,
                result_drop,
            },
            // Yielded or never resumed: the row still owns the whole frame.
            ResumeOutcome::Yielded { .. } | ResumeOutcome::Cancelled => Self::Frame(task.frame),
        }
    }

    fn release(self) {
        match self {
            Self::Frame(frame) => {
                // SAFETY: the row left the table (or was never resumed), so this
                // is the frame's only holder, torn down exactly once.
                unsafe { frame.teardown() };
            }
            Self::Finished {
                result,
                exception,
                result_drop,
            } => {
                // SAFETY: the row left the table, so nothing awaits `result`
                // and this is the only release it will see.
                unsafe { result_drop.release(result) };
                if let Some(exception) = exception {
                    // SAFETY: the capture is not re-stashed; this is its sole owner.
                    unsafe { exception.discard() };
                }
            }
        }
    }
}

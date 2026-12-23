//! What becomes of a machine the round resumed: its row filed, or its result
//! sent home.
//!
//! Entry: the outcomes of one pass of [`crate::coro_round`], whose rows are
//! still marked running. Exit: every row settled under one table borrow, and the
//! results lent by other threads posted once the table is let go. An abandoned
//! machine is settled like any other: [`TaskTable::insert_done`] diverts its
//! outcome.

use core::mem;

use crate::coro::types::{CoroOrigin, Listing, OwedWake, ResultDrop};
use crate::coro::StashedException;
use crate::handle_bind::{HandleOwner, RunOrigin};
use crate::inbox::{self, Loan};
use crate::resume_cells::{NO_DEPENDENCY, PARKED_ON_WAIT_LIST};
use crate::task_table::{TaskEntry, TaskTable};
use crate::thread::file_into_tasks;
use crate::{carrier_registry, loan};

/// One resumed coroutine's settlement, computed with the table released
/// during the resume loop and applied once the whole pass is drained. Both
/// completion paths (raised exception, `MACHINE_STATE_DONE`) collapse to the same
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
    /// Count a spawned machine that finished off this carrier's load, which
    /// counted it in when it left the injector.
    fn count_finished_launch(&self, table: &TaskTable, id: i64) {
        let spawned = table.coro_origin(id).is_some_and(CoroOrigin::is_spawned);
        match (self, spawned) {
            (Self::Done { .. }, true) => carrier_registry::note_finished(),
            (Self::Done { .. }, false) | (Self::Yielded { .. }, _) => {}
        }
    }

    /// Whether the resume moved the machine on.
    ///
    /// One that yields with nothing to wait for has, whatever its state word
    /// says: a loop comes back to the state it left.
    pub(crate) fn made_progress(&self) -> bool {
        match self {
            Self::Done { .. } => true,
            Self::Yielded { park_dep, state } => {
                *park_dep == NO_DEPENDENCY || *state == StateWord::Advanced
            }
        }
    }
}

/// File a pass's outcomes under one table borrow, then post home the results of
/// the coroutines this carrier ran for another thread.
pub(crate) fn settle_pass(outcomes: Vec<(i64, ResumeOutcome)>) {
    let mut lent: Vec<(HandleOwner, Loan)> = Vec::new();
    file_into_tasks(|table| {
        for (id, outcome) in outcomes {
            outcome.count_finished_launch(table, id);
            lent.extend(file_outcome(table, id, outcome));
        }
    });
    for (owner, loan) in lent {
        loan::post_completed(owner, loan);
    }
}

/// File one outcome. Answers the result to post home when the coroutine was
/// another thread's: a `Done` row left here would answer a consume this carrier
/// never issues while the owner waits on one that never comes.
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
                let loan = Loan {
                    handle: id,
                    result,
                    exception,
                    result_drop,
                };
                Some((owner, loan))
            }
            Some(CoroOrigin::Spawned(RunOrigin::Owned) | CoroOrigin::Called { .. }) | None => {
                table.insert_done(id, result, exception, result_drop);
                None
            }
        },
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

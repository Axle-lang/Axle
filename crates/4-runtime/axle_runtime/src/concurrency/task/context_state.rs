//! What an execution context owns besides its registers and its arena, as one
//! value the switch trades.
//!
//! A carrier runs many tasks on one thread, and each of them — the carrier frame
//! included — has its own exception state, profiler shadow stack and coroutine
//! scheduler state, while the thread has one set of cells for each. So every
//! switch parks the leaving context's set and installs the entering one's. The
//! set is one struct with one [`ContextState::trade`], and both sides of the
//! switch call it: a piece of state added here reaches both, where a list
//! spelled at each site is a list one of them forgets.
//!
//! The arena travels with the context too, but through the context word
//! (`ctx_extra`) rather than here, because the carrier mints it at the switch.

use crate::exception::context::{self, ContextExceptions};
use crate::profile::{self, ContextFrames};
use crate::resume_cells::{PARK_DEP, RESUMING};

/// The state of whichever side of a switch is *not* running: a parked task's
/// own, or the carrier frame's while the task runs.
pub(crate) struct ContextState {
    exceptions: ContextExceptions,
    profile_frames: ContextFrames,
    scheduler: ContextScheduler,
}

impl ContextState {
    /// The state of a context that has never run.
    pub(crate) fn empty() -> ContextState {
        ContextState {
            exceptions: ContextExceptions::empty(),
            profile_frames: ContextFrames::new(),
            scheduler: ContextScheduler::empty(),
        }
    }

    /// Exchange the thread's cells with the state parked here.
    ///
    /// A switch calls it with the entering context's state on the way in and
    /// the same value on the way back out, so the two calls are a round trip.
    pub(crate) fn trade(&mut self) {
        context::swap(&mut self.exceptions);
        profile::swap_frames(&mut self.profile_frames);
        self.scheduler.trade();
    }
}

/// The coroutine scheduler state of one context: which machine a resume in
/// flight belongs to ([`RESUMING`]), and the dependency that resume last found
/// pending ([`PARK_DEP`]).
///
/// Left on the thread, the values a task set would be what the carrier reads
/// back, and a task that parked with a resume of its own on its stack would come
/// back under the carrier's value and record no park dependency for the rest of
/// that resume.
struct ContextScheduler {
    resuming: i64,
    park_dep: i64,
}

impl ContextScheduler {
    /// The state of a context that has never driven a resume.
    const fn empty() -> ContextScheduler {
        ContextScheduler {
            resuming: 0,
            park_dep: 0,
        }
    }

    fn trade(&mut self) {
        self.resuming = RESUMING.with(|r| r.replace(self.resuming));
        self.park_dep = PARK_DEP.with(|d| d.replace(self.park_dep));
    }
}

//! A read-write lock whose waits park the task rather than the thread.

use std::collections::{HashMap, HashSet, VecDeque};

use crate::hash::FxBuildHasher;
use crate::sync::{current_tid, Mutex};

use super::closed::{or_closed, Openness};
use super::list::{self, WaitList, Waiter};
use super::{poll_or_park, wait_until_spinning, Closed, Holder, NotHeld, Poll};

/// Many readers or one writer, and a writer in line stops the next reader.
///
/// Without that, a steady stream of readers is a writer that never runs, and
/// nothing reports it. A reader already inside is the exception: refusing its
/// second hold while a writer waits would deadlock it on itself, since the
/// writer waits on its first.
///
/// Not re-entrant across the two sides: a writer that asks for the write side
/// again, or a reader for the write side, waits on itself. Every hold is
/// recorded against its [`Holder`], so only the holder that took a hold may
/// release it — a stray `read_unlock` is refused rather than spending another
/// reader's hold and letting a writer in beside it.
///
/// Readers and writers wait on two lists, and a release wakes only who can
/// proceed: the last reader out wakes one writer, and a writer's release wakes
/// the next writer in line, or every waiting reader once no writer is.
///
/// [`TaskRwLock::close`] ends the waits of a lock nobody can release any more:
/// they answer [`Closed`] unless the lock was free for them.
pub struct TaskRwLock {
    state: Mutex<RwState>,
}

/// One holder's read holds, and the thread it took the first on.
#[derive(Debug, Clone, Copy)]
struct ReadHold {
    count: u32,
    thread: u64,
}

struct RwState {
    readers: HashMap<Holder, ReadHold, FxBuildHasher>,
    writer: Option<Holder>,
    /// The thread the writer took the lock on, read the way
    /// [`super::TaskLock`] reads its owner's.
    writer_thread: u64,
    /// Writers that found the lock taken and have not had it yet. A set of
    /// holders rather than a count: a coroutine asks again at every resume,
    /// and each ask must find its place, not take a second one.
    writers_in_line: HashSet<Holder, FxBuildHasher>,
    closed: Openness,
    read_waiters: WaitList,
    write_waiters: WaitList,
}

impl TaskRwLock {
    /// An unlocked lock.
    pub const fn new() -> TaskRwLock {
        TaskRwLock {
            state: Mutex::new(RwState::new()),
        }
    }

    /// Take a read hold, waiting while a writer has the lock or is in line;
    /// [`Closed`] if the lock closed while it was refused.
    pub fn read(&self) -> Result<(), Closed> {
        let me = Holder::current();
        wait_until_spinning(
            &self.state,
            |s| &mut s.read_waiters,
            RwState::holder_runs_elsewhere,
            |s| or_closed(s.take_read(me), s.closed),
        )
    }

    /// Take the write hold, waiting while any reader or writer has the lock;
    /// [`Closed`] if the lock closed while it was refused.
    ///
    /// A writer in line stops the readers, so a writer that leaves the line
    /// without the lock — closed — gives its place back.
    pub fn write(&self) -> Result<(), Closed> {
        let me = Holder::current();
        wait_until_spinning(
            &self.state,
            |s| &mut s.write_waiters,
            RwState::holder_runs_elsewhere,
            |s| s.take_write_in_line(me),
        )
    }

    /// Take a read hold, or answer that the caller has to wait for one.
    ///
    /// The suspend form of [`TaskRwLock::read`].
    pub fn poll_read(&self) -> Poll<Result<(), Closed>> {
        let me = Holder::current();
        poll_or_park(
            &self.state,
            |s| &mut s.read_waiters,
            |s| or_closed(s.take_read(me), s.closed),
        )
    }

    /// Take the write hold, or answer that the caller has to wait for it.
    ///
    /// The suspend form of [`TaskRwLock::write`]. A writer refused keeps one
    /// place in line across resumes.
    pub fn poll_write(&self) -> Poll<Result<(), Closed>> {
        let me = Holder::current();
        poll_or_park(
            &self.state,
            |s| &mut s.write_waiters,
            |s| s.take_write_in_line(me),
        )
    }

    /// End every wait that has not been satisfied, now and from here on.
    /// Idempotent: the waiters are woken by the first call alone, and they find
    /// the lock closed when they look again.
    pub fn close(&self) {
        let (readers, writers) = {
            let mut state = self.state.lock();
            if state.closed == Openness::Shut {
                return;
            }
            state.closed = Openness::Shut;
            (state.read_waiters.drain(), state.write_waiters.drain())
        };
        list::wake_all(readers);
        list::wake_all(writers);
    }

    /// Take a read hold without waiting.
    pub fn try_read(&self) -> bool {
        matches!(
            self.state.lock().take_read(Holder::current()),
            Poll::Ready(())
        )
    }

    /// Take the write hold without waiting.
    pub fn try_write(&self) -> bool {
        matches!(
            self.state.lock().take_write(Holder::current()),
            Poll::Ready(())
        )
    }

    /// Release one of the caller's read holds; refused when it holds none. The
    /// last reader out wakes one writer: a waiting reader is only waiting
    /// because a writer is in line, so a writer is the one that can proceed.
    pub fn read_unlock(&self) -> Result<(), NotHeld> {
        let me = Holder::current();
        let next_writer = {
            let mut state = self.state.lock();
            state.release_read(me)?;
            if !state.readers.is_empty() {
                return Ok(());
            }
            state.write_waiters.pop()
        };
        list::wake(next_writer);
        Ok(())
    }

    /// Release the write hold, which only the writer may do. The next writer
    /// in line goes first; with none in line, every waiting reader goes at
    /// once.
    pub fn write_unlock(&self) -> Result<(), NotHeld> {
        let me = Holder::current();
        let (writer, readers) = {
            let mut state = self.state.lock();
            if state.writer != Some(me) {
                return Err(NotHeld);
            }
            state.writer = None;
            me.let_go();
            state.admitted_after_write()
        };
        list::wake(writer);
        list::wake_all(readers);
        Ok(())
    }

    /// How many readers are registered as waiting. Test-only, like
    /// [`WaitList::len`].
    #[cfg(test)]
    pub(super) fn waiting_readers(&self) -> usize {
        self.state.lock().read_waiters.len()
    }
}

impl Default for TaskRwLock {
    fn default() -> Self {
        TaskRwLock::new()
    }
}

impl RwState {
    const fn new() -> RwState {
        RwState {
            readers: HashMap::with_hasher(FxBuildHasher::new()),
            writer: None,
            writer_thread: 0,
            writers_in_line: HashSet::with_hasher(FxBuildHasher::new()),
            closed: Openness::Open,
            read_waiters: WaitList::new(),
            write_waiters: WaitList::new(),
        }
    }

    fn take_read(&mut self, me: Holder) -> Poll<()> {
        if let Some(hold) = self.readers.get_mut(&me) {
            let Some(count) = hold.count.checked_add(1) else {
                crate::diag::abort_with_diag(format_args!(
                    "a read lock was re-entered past its hold counter"
                ))
            };
            hold.count = count;
            return Poll::Ready(());
        }
        if self.writer.is_some() || !self.writers_in_line.is_empty() {
            return Poll::Pending;
        }
        me.took_hold();
        self.readers.insert(
            me,
            ReadHold {
                count: 1,
                thread: current_tid(),
            },
        );
        Poll::Ready(())
    }

    /// A writer's look, standing it in line while it is refused and taking it
    /// out once it has an answer — the hold, or the close. Idempotent per
    /// holder, so a look repeated at every resume keeps one place.
    fn take_write_in_line(&mut self, me: Holder) -> Poll<Result<(), Closed>> {
        let verdict = or_closed(self.take_write(me), self.closed);
        match verdict {
            Poll::Pending => {
                self.writers_in_line.insert(me);
            }
            Poll::Ready(_) => {
                self.writers_in_line.remove(&me);
            }
        }
        verdict
    }

    fn take_write(&mut self, me: Holder) -> Poll<()> {
        if self.writer.is_none() && self.readers.is_empty() {
            me.took_hold();
            self.writer = Some(me);
            self.writer_thread = current_tid();
            Poll::Ready(())
        } else {
            Poll::Pending
        }
    }

    /// Give back one of `me`'s read holds, or refuse: a holder with none has
    /// nothing to give back, whatever the other readers hold.
    fn release_read(&mut self, me: Holder) -> Result<(), NotHeld> {
        let Some(hold) = self.readers.get_mut(&me) else {
            return Err(NotHeld);
        };
        if hold.count > 1 {
            hold.count -= 1;
        } else {
            self.readers.remove(&me);
            me.let_go();
        }
        Ok(())
    }

    /// Who a write release lets in, taken off their lists. A writer in line
    /// still stops readers, so waking them would only re-park them; it may be
    /// spinning rather than registered, in which case it takes the lock itself
    /// and nobody is owed a wake.
    fn admitted_after_write(&mut self) -> (Option<Waiter>, VecDeque<Waiter>) {
        if !self.writers_in_line.is_empty() {
            (self.write_waiters.pop(), VecDeque::new())
        } else {
            (None, self.read_waiters.drain())
        }
    }

    /// Whether a refused waiter may see the lock freed without a wake: some
    /// holder took its hold on another thread and may be running there.
    fn holder_runs_elsewhere(&self) -> bool {
        let here = current_tid();
        match self.writer {
            Some(_) => self.writer_thread != here,
            None => self.readers.values().any(|hold| hold.thread != here),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The writer the tests stand in line.
    const WRITER_IN_LINE: i64 = 99;

    /// A writer refused twice keeps one place in line, and its hold takes it
    /// out: the second look of a coroutine's resume must not count it again.
    #[test]
    fn test_take_write_in_line_keeps_one_place_per_writer() {
        let mut state = RwState::new();
        let reader = Holder::Task(1);
        let writer = Holder::Coro(2);
        assert!(matches!(state.take_read(reader), Poll::Ready(())));
        assert!(matches!(state.take_write_in_line(writer), Poll::Pending));
        assert!(matches!(state.take_write_in_line(writer), Poll::Pending));
        assert_eq!(state.writers_in_line.len(), 1);
        assert_eq!(state.release_read(reader), Ok(()));
        assert!(matches!(
            state.take_write_in_line(writer),
            Poll::Ready(Ok(()))
        ));
        assert!(state.writers_in_line.is_empty());
    }

    #[test]
    fn test_take_read_writer_in_line_is_pending() {
        let mut state = RwState::new();
        assert!(matches!(state.take_read(Holder::Task(1)), Poll::Ready(())));
        state.writers_in_line.insert(Holder::Task(WRITER_IN_LINE));
        assert!(matches!(state.take_read(Holder::Task(2)), Poll::Pending));
        assert_eq!(state.readers.len(), 1, "a refused read takes no hold");
    }

    #[test]
    fn test_take_read_no_writer_in_line_is_ready() {
        let mut state = RwState::new();
        assert!(matches!(state.take_read(Holder::Task(1)), Poll::Ready(())));
        assert!(matches!(state.take_read(Holder::Task(2)), Poll::Ready(())));
        assert_eq!(state.readers.len(), 2);
    }

    /// A reader already inside is let in again past a writer in line, which
    /// waits on that very hold.
    #[test]
    fn test_take_read_again_by_a_holder_passes_a_writer_in_line() {
        let mut state = RwState::new();
        let reader = Holder::Task(1);
        assert!(matches!(state.take_read(reader), Poll::Ready(())));
        state.writers_in_line.insert(Holder::Task(WRITER_IN_LINE));
        assert!(matches!(state.take_read(reader), Poll::Ready(())));
        assert_eq!(state.release_read(reader), Ok(()));
        assert_eq!(state.release_read(reader), Ok(()));
        assert!(state.readers.is_empty());
    }

    /// A read release by a holder with no read hold is refused, and the other
    /// reader's hold still keeps a writer out.
    #[test]
    fn test_release_read_by_a_stranger_is_refused_and_keeps_the_writer_out() {
        let mut state = RwState::new();
        assert!(matches!(state.take_read(Holder::Task(1)), Poll::Ready(())));
        assert_eq!(state.release_read(Holder::Task(2)), Err(NotHeld));
        assert!(matches!(state.take_write(Holder::Task(3)), Poll::Pending));
    }

    /// A writer's release with a writer in line admits no reader: they would
    /// find the writer in line and park again.
    #[test]
    fn test_write_release_with_a_writer_in_line_admits_no_reader() {
        let mut state = RwState::new();
        state.read_waiters.push(&test_task(10));
        state.write_waiters.push(&test_task(20));
        state.writers_in_line.insert(Holder::Task(WRITER_IN_LINE));
        let (writer, readers) = state.admitted_after_write();
        assert!(matches!(writer, Some(Waiter::Handle { handle: 20, .. })));
        assert!(readers.is_empty());
        assert_eq!(state.read_waiters.len(), 1, "the reader stays registered");
    }

    /// A task waiter whose home is a fresh inbox: the lists under test never wake it.
    fn test_task(handle: i64) -> Waiter {
        Waiter::Handle {
            handle,
            home: std::sync::Arc::new(crate::inbox::CarrierInbox::new()),
        }
    }

    #[test]
    fn test_write_release_with_no_writer_in_line_admits_every_reader() {
        let mut state = RwState::new();
        state.read_waiters.push(&test_task(10));
        state.read_waiters.push(&test_task(11));
        let (writer, readers) = state.admitted_after_write();
        assert!(writer.is_none());
        assert_eq!(readers.len(), 2);
    }

    #[test]
    fn test_try_read_after_write_unlock_is_ready() {
        let lock = TaskRwLock::new();
        assert!(lock.try_write());
        assert!(!lock.try_read(), "the writer holds it");
        lock.write_unlock()
            .expect("the writer releases its own hold");
        assert!(lock.try_read());
    }
}

//! What is left to analyse, and in which order.
//!
//! An analysis covers a whole project and costs far more than any request, so how
//! many run, and for whom, is what decides whether the editor feels quick. The
//! rules are here, without a clock or a thread, and the workers of
//! [`super::reanalysis`] only obey them:
//!
//! - one request per document: a newer one replaces it;
//! - an edit waits for the typing to settle, and then goes before anything else;
//! - a refresh (a file opened, saved or changed on disk) starts only when nothing
//!   runs, because the analysis that is running may answer it;
//! - an analysis answers the requests made before it read the buffers, and no
//!   later one.

use std::cmp::Reverse;
use std::time::{Duration, Instant};

use tower_lsp::lsp_types::Url;

use crate::session::document::SnapshotId;

/// How long the typing must pause before an edit is analysed: long enough to
/// fold a burst of keystrokes into one run, short enough that diagnostics do not
/// feel late.
const SETTLE: Duration = Duration::from_millis(150);

/// Why a document waits, in increasing urgency.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Cause {
    /// Its text is the one already analysed, or the first; what it reads moved.
    Refreshed,
    /// The author is typing in it.
    Edited,
}

/// One document waiting for an analysis.
#[derive(Debug)]
struct Request {
    uri: Url,
    cause: Cause,
    due: Instant,
    asked: SnapshotId,
}

/// One analysis handed to a worker.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Run {
    pub(crate) uri: Url,
    /// Taken before the buffers are read, so a later request is never mistaken
    /// for one this run answers.
    pub(crate) snapshot: SnapshotId,
}

/// What a worker does next.
#[derive(Debug, PartialEq, Eq)]
#[must_use]
pub(crate) enum Next {
    Run(Run),
    /// Nothing is due before this instant.
    WaitUntil(Instant),
    /// Nothing is due until something is asked or a run finishes.
    Idle,
}

/// The documents waiting for an analysis, and how many are being analysed.
#[derive(Debug, Default)]
pub(crate) struct Backlog {
    waiting: Vec<Request>,
    running: usize,
    clock: SnapshotId,
}

impl Backlog {
    /// The author changed `uri` at `now`.
    pub(crate) fn edited(&mut self, uri: Url, now: Instant) {
        self.ask(uri, Cause::Edited, now + SETTLE);
    }

    /// `uris` must be read again although their text did not change; they run in
    /// the order given.
    pub(crate) fn refreshed(&mut self, uris: impl IntoIterator<Item = Url>, now: Instant) {
        for uri in uris {
            // A pending edit keeps its rank: only its wait is cut short.
            let cause = self
                .waiting
                .iter()
                .find(|request| request.uri == uri)
                .map_or(Cause::Refreshed, |request| request.cause);
            self.ask(uri, cause, now);
        }
    }

    /// `uri` is closed: nobody reads its analysis.
    pub(crate) fn forget(&mut self, uri: &Url) {
        self.waiting.retain(|request| request.uri != *uri);
    }

    /// The next thing to do at `now`. A [`Next::Run`] counts as running until
    /// [`Self::finished`].
    pub(crate) fn next(&mut self, now: Instant) -> Next {
        let running = self.running;
        let may_start = |request: &Request| match request.cause {
            Cause::Edited => true,
            Cause::Refreshed => running == 0,
        };
        let first = self
            .waiting
            .iter()
            .enumerate()
            .filter(|(_, request)| request.due <= now && may_start(request))
            .max_by_key(|(_, request)| (request.cause, request.due, Reverse(request.asked)))
            .map(|(index, _)| index);
        if let Some(index) = first {
            let request = self.waiting.remove(index);
            self.running += 1;
            return Next::Run(Run {
                uri: request.uri,
                snapshot: self.tick(),
            });
        }
        self.waiting
            .iter()
            .filter(|request| request.due > now)
            .map(|request| request.due)
            .min()
            .map_or(Next::Idle, Next::WaitUntil)
    }

    /// The run that read the buffers at `snapshot` is over and gave an analysis
    /// to `answered`.
    pub(crate) fn finished(&mut self, snapshot: SnapshotId, answered: &[Url]) {
        self.running = self.running.saturating_sub(1);
        self.waiting
            .retain(|request| request.asked > snapshot || !answered.contains(&request.uri));
    }

    fn ask(&mut self, uri: Url, cause: Cause, due: Instant) {
        self.forget(&uri);
        let asked = self.tick();
        self.waiting.push(Request {
            uri,
            cause,
            due,
            asked,
        });
    }

    fn tick(&mut self) -> SnapshotId {
        self.clock = self.clock.next();
        self.clock
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(name: &str) -> Url {
        Url::parse(&format!("file:///project/{name}.axle")).expect("a file URL")
    }

    fn run_of(next: Next) -> Run {
        match next {
            Next::Run(run) => run,
            other => panic!("expected a run, got {other:?}"),
        }
    }

    #[test]
    fn test_next_an_empty_backlog_is_idle() {
        assert_eq!(Backlog::default().next(Instant::now()), Next::Idle);
    }

    #[test]
    fn test_next_an_edit_waits_for_the_typing_to_settle() {
        let (mut backlog, start) = (Backlog::default(), Instant::now());
        backlog.edited(file("a"), start);
        assert_eq!(backlog.next(start), Next::WaitUntil(start + SETTLE));
        assert_eq!(run_of(backlog.next(start + SETTLE)).uri, file("a"));
        assert_eq!(backlog.next(start + SETTLE), Next::Idle);
    }

    #[test]
    fn test_edited_again_restarts_the_wait_and_runs_once() {
        let (mut backlog, start) = (Backlog::default(), Instant::now());
        let second = start + SETTLE / 2;
        backlog.edited(file("a"), start);
        backlog.edited(file("a"), second);
        assert_eq!(
            backlog.next(start + SETTLE),
            Next::WaitUntil(second + SETTLE)
        );
        assert_eq!(run_of(backlog.next(second + SETTLE)).uri, file("a"));
        assert_eq!(backlog.next(second + SETTLE), Next::Idle);
    }

    #[test]
    fn test_refreshed_runs_in_the_order_given_and_one_at_a_time() {
        let (mut backlog, now) = (Backlog::default(), Instant::now());
        backlog.refreshed([file("saved"), file("other")], now);
        let first = run_of(backlog.next(now));
        assert_eq!(first.uri, file("saved"));
        assert_eq!(backlog.next(now), Next::Idle, "the first may answer it");
        backlog.finished(first.snapshot, &[file("saved")]);
        assert_eq!(run_of(backlog.next(now)).uri, file("other"));
    }

    #[test]
    fn test_finished_drops_every_request_its_analysis_answers() {
        let (mut backlog, now) = (Backlog::default(), Instant::now());
        backlog.refreshed([file("a"), file("b"), file("c")], now);
        let run = run_of(backlog.next(now));
        backlog.finished(run.snapshot, &[file("a"), file("b")]);
        assert_eq!(run_of(backlog.next(now)).uri, file("c"));
        assert_eq!(backlog.next(now), Next::Idle);
    }

    #[test]
    fn test_finished_keeps_a_request_made_after_the_buffers_were_read() {
        let (mut backlog, now) = (Backlog::default(), Instant::now());
        backlog.refreshed([file("a")], now);
        let run = run_of(backlog.next(now));
        backlog.refreshed([file("a")], now);
        backlog.finished(run.snapshot, &[file("a")]);
        assert_eq!(run_of(backlog.next(now)).uri, file("a"));
    }

    #[test]
    fn test_next_an_edit_starts_beside_a_run_and_before_a_refresh() {
        let (mut backlog, start) = (Backlog::default(), Instant::now());
        backlog.refreshed([file("a"), file("b")], start);
        let refresh = run_of(backlog.next(start));
        backlog.edited(file("c"), start);
        let later = start + SETTLE;
        assert_eq!(run_of(backlog.next(later)).uri, file("c"));
        backlog.finished(refresh.snapshot, &[]);
        assert_eq!(backlog.next(later), Next::Idle, "the edit still runs");
    }

    #[test]
    fn test_refreshed_a_pending_edit_runs_at_once_beside_a_run() {
        let (mut backlog, now) = (Backlog::default(), Instant::now());
        backlog.refreshed([file("a")], now);
        let _running = run_of(backlog.next(now));
        backlog.edited(file("b"), now);
        backlog.refreshed([file("b")], now);
        assert_eq!(run_of(backlog.next(now)).uri, file("b"));
    }

    #[test]
    fn test_forget_a_closed_document_is_never_analysed() {
        let (mut backlog, now) = (Backlog::default(), Instant::now());
        backlog.refreshed([file("a"), file("b")], now);
        backlog.forget(&file("a"));
        assert_eq!(run_of(backlog.next(now)).uri, file("b"));
    }

    #[test]
    fn test_finished_with_no_answer_lets_the_next_refresh_start() {
        let (mut backlog, now) = (Backlog::default(), Instant::now());
        backlog.refreshed([file("a"), file("b")], now);
        let run = run_of(backlog.next(now));
        backlog.finished(run.snapshot, &[]);
        assert_eq!(run_of(backlog.next(now)).uri, file("b"));
    }
}

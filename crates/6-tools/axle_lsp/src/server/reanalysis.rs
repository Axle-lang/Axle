//! The workers that keep every open document's analysis current.
//!
//! A notification handler only files a request and returns: the server serves a
//! handful of messages at once, so a handler that waited for an analysis would
//! hold a place a hover needs. What runs, and when, is [`Backlog`]'s answer.
//!
//! One analysis covers a whole project, and it is given to **every** open
//! document it covers. The documents of one project share one program in memory,
//! and saving a file reads the project once however many of its files are open.
//!
//! Entry: the open buffers. Exit: each covered document carries the report of the
//! text it holds, and its diagnostics are published. A result computed on a text
//! that has moved on is dropped.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Instant;

use dashmap::DashMap;
use tokio::sync::Notify;
use tokio::task;
use tokio::time;
use tower_lsp::lsp_types::{Diagnostic, Url};
use tower_lsp::Client;

use super::backlog::{Backlog, Next, Run};
use super::client_refresh::RefreshSupport;
use super::dispatch::trapped;
use super::retention::{to_release, Holding, ProgramKey};
use crate::diagnostics;
use crate::session::analysis::{analyze_once, analyze_unit, Analysis, AnalysisReport, OpenBuffers};
use crate::session::document::{Document, Landing, SnapshotId};

/// How many analyses run at once: the text being typed, and the older one it
/// overtook. More would only multiply the memory of results nobody reads.
const WORKERS: usize = 2;

/// The open documents and the analyses they wait for.
pub(crate) struct Reanalysis {
    documents: Arc<DashMap<Url, Document>>,
    client: Client,
    backlog: Mutex<Backlog>,
    /// Signalled when a request is filed or a run finishes.
    changed: Notify,
    refresh: RefreshSupport,
    /// Orders the questions of the author, see [`Self::asked_about`].
    questions: AtomicU64,
}

/// One open document as a run found it.
struct OpenDocument {
    uri: Url,
    version: i32,
}

/// The diagnostics of one document, for the version they describe.
struct Publication {
    uri: Url,
    version: i32,
    diagnostics: Vec<Diagnostic>,
}

impl Reanalysis {
    pub(crate) fn new(documents: Arc<DashMap<Url, Document>>, client: Client) -> Self {
        Self {
            documents,
            client,
            backlog: Mutex::default(),
            changed: Notify::new(),
            refresh: RefreshSupport::default(),
            questions: AtomicU64::default(),
        }
    }

    /// What the client accepts to be told once an analysis has landed.
    pub(crate) fn refresh(&self) -> &RefreshSupport {
        &self.refresh
    }

    /// Start the workers. They live as long as the server's runtime.
    pub(crate) fn start(self: &Arc<Self>) {
        for _ in 0..WORKERS {
            task::spawn(Arc::clone(self).work());
        }
    }

    /// The author changed `uri`.
    pub(crate) fn edited(&self, uri: Url) {
        let _ = self.note_question(&uri);
        self.backlog().edited(uri, Instant::now());
        self.changed.notify_waiters();
    }

    /// Read `uri` as soon as nothing runs.
    pub(crate) fn opened(&self, uri: Url) {
        let _ = self.note_question(&uri);
        self.backlog().refreshed([uri], Instant::now());
        self.changed.notify_waiters();
    }

    /// The author points at a place of `uri`: it is one of the documents that keep
    /// their program, and is analysed again when it had given it up.
    ///
    /// Only a question about a place counts. Colours and lenses are asked for by
    /// the editor itself after every analysis, and counting those would make two
    /// documents take the place of each other without end.
    pub(crate) fn asked_about(&self, uri: &Url) {
        if self.note_question(uri) {
            self.backlog().refreshed([uri.clone()], Instant::now());
            self.changed.notify_waiters();
        }
    }

    /// Whether `uri` has to be analysed before it can answer.
    fn note_question(&self, uri: &Url) -> bool {
        let moment = self.questions.fetch_add(1, Ordering::Relaxed) + 1;
        self.documents
            .get_mut(uri)
            .is_some_and(|mut document| document.asked_at(moment))
    }

    /// A file changed on disk: every open document may read it. `first` is the
    /// one the author is looking at.
    pub(crate) fn disk_changed(&self, first: Option<Url>) {
        let others: Vec<Url> = self
            .documents
            .iter()
            .map(|entry| entry.key().clone())
            .filter(|uri| Some(uri) != first.as_ref())
            .collect();
        self.backlog()
            .refreshed(first.into_iter().chain(others), Instant::now());
        self.changed.notify_waiters();
    }

    /// `uri` is closed.
    pub(crate) fn closed(&self, uri: &Url) {
        self.backlog().forget(uri);
    }

    fn backlog(&self) -> MutexGuard<'_, Backlog> {
        // The backlog holds no half-made state between two statements that can
        // panic, so a poisoned lock still guards a coherent value.
        self.backlog.lock().unwrap_or_else(PoisonError::into_inner)
    }

    async fn work(self: Arc<Self>) {
        loop {
            // Taken before the backlog is read, or a request filed in between
            // would wake nobody.
            let changed = self.changed.notified();
            let next = self.backlog().next(Instant::now());
            match next {
                Next::Run(run) => self.run(run).await,
                Next::WaitUntil(due) => tokio::select! {
                    () = changed => {}
                    () = time::sleep_until(due.into()) => {}
                },
                Next::Idle => changed.await,
            }
        }
    }

    /// One analysis, from the buffers to the published diagnostics.
    async fn run(self: &Arc<Self>, run: Run) {
        let snapshot = run.snapshot;
        let worker = Arc::clone(self);
        // The analysis is CPU-bound and reads files, and freeing the program it
        // replaces is long too: both stay off the threads that answer requests.
        let landed = task::spawn_blocking(move || worker.analyse(&run)).await;
        let publications = landed.unwrap_or_else(|error| {
            tracing::error!(%error, "analysis task failed to join");
            Vec::new()
        });

        let answered: Vec<Url> = publications.iter().map(|p| p.uri.clone()).collect();
        self.backlog().finished(snapshot, &answered);
        self.changed.notify_waiters();

        for publication in publications {
            self.publish(publication).await;
        }
        if !answered.is_empty() {
            self.refresh.ask(&self.client);
        }
    }

    async fn publish(&self, publication: Publication) {
        let is_current = self
            .documents
            .get(&publication.uri)
            .is_some_and(|document| document.version == publication.version);
        if is_current {
            self.client
                .publish_diagnostics(
                    publication.uri,
                    publication.diagnostics,
                    Some(publication.version),
                )
                .await;
        }
    }

    /// Analyse the project of `run`'s document and install the result in every
    /// open document it covers.
    fn analyse(&self, run: &Run) -> Vec<Publication> {
        let (open, buffers) = self.open_documents();
        let Some(active) = open.iter().find(|document| document.uri == run.uri) else {
            return Vec::new();
        };
        match trapped(|| reports_covering(active, &open, &buffers)) {
            Ok(reports) => {
                let publications = reports
                    .into_iter()
                    .filter_map(|(document, report)| self.land(document, report, run.snapshot))
                    .collect();
                self.release_the_unread();
                publications
            }
            Err(reason) => {
                // The squiggles on screen describe a text that has since changed;
                // showing none is the honest answer to an analysis that did not
                // finish.
                tracing::error!(uri = %run.uri, %reason, "analysis panicked");
                vec![Publication {
                    uri: active.uri.clone(),
                    version: active.version,
                    diagnostics: Vec::new(),
                }]
            }
        }
    }

    /// Take their program from the documents that do not fit in what the server
    /// keeps.
    fn release_the_unread(&self) {
        let holdings = self
            .documents
            .iter()
            .map(|entry| Holding {
                uri: entry.key().clone(),
                programs: entry.programs().into_iter().map(key_of).collect(),
                last_question: entry.last_question(),
            })
            .collect();
        for uri in to_release(holdings) {
            let retired = self.documents.get_mut(&uri).map(|mut doc| doc.release());
            // Dropped here, once the document is unlocked: this frees a program.
            drop(retired);
        }
    }

    /// Every open document and the text it holds, read together.
    fn open_documents(&self) -> (Vec<OpenDocument>, OpenBuffers) {
        let mut open = Vec::new();
        let mut buffers = OpenBuffers::default();
        for entry in self.documents.iter() {
            buffers.insert(entry.key(), entry.text());
            open.push(OpenDocument {
                uri: entry.key().clone(),
                version: entry.version,
            });
        }
        (open, buffers)
    }

    /// Install `report` in `document` unless its text moved on, and say what to
    /// publish for it.
    fn land(
        &self,
        document: &OpenDocument,
        report: AnalysisReport,
        snapshot: SnapshotId,
    ) -> Option<Publication> {
        let diagnostics = diagnostics::collect_for_source(&report, report.source_id);
        let replaced = self
            .documents
            .get_mut(&document.uri)?
            .install(Landing {
                report,
                version: document.version,
                snapshot,
            })
            .ok()?;
        // Dropped here, once the document is unlocked: this may free a program.
        drop(replaced);
        Some(Publication {
            uri: document.uri.clone(),
            version: document.version,
            diagnostics,
        })
    }
}

fn key_of(program: &Arc<Analysis>) -> ProgramKey {
    ProgramKey {
        address: Arc::as_ptr(program) as usize,
    }
}

/// The report of `active`, and of each other open document the same analysis
/// covers.
fn reports_covering<'a>(
    active: &'a OpenDocument,
    open: &'a [OpenDocument],
    buffers: &OpenBuffers,
) -> Vec<(&'a OpenDocument, AnalysisReport)> {
    // A URI that is no file (an untitled buffer) has no place on disk: it is
    // analysed alone, because a relative path made from it would resolve against
    // the server's working directory and pull in an unrelated project.
    let Ok(path) = active.uri.to_file_path() else {
        let text = buffers.text_of(&active.uri).unwrap_or_default();
        return vec![(active, analyze_once(text, active.uri.path()))];
    };
    let unit = analyze_unit(&axle_project::model::discover(&path), &path, buffers);
    let shared: Vec<_> = open
        .iter()
        .filter(|document| document.uri != active.uri)
        .filter_map(|document| {
            let path = document.uri.to_file_path().ok()?;
            Some((document, unit.report_of(&path)?))
        })
        .collect();
    let mut reports = vec![(active, unit.report)];
    reports.extend(shared);
    reports
}

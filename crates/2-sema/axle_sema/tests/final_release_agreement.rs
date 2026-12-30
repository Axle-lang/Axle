//! One property: **no body of a `compile_pass` sample releases a value twice,
//! read from the finished program and not from the decisions that wrote it.**
//!
//! `hir_checks::ownership::final_exit` files what it reads on
//! `Subject::FinalRelease`. A second release there is a pass that copied or moved
//! a release after the ledger closed.
//!
//! The floor counts the bodies the check followed, so a walk that refuses
//! everything cannot pass by saying nothing. The leaks are printed and not
//! refused: `--nocapture` shows them.

mod support;

use std::path::PathBuf;
use std::thread;

use axle_sema::{analyze_recovering, AnalyzeOptions};
use axle_sema_decisions::{recorder, Blocker, Outcome, Subject};

/// Fewer bodies followed than this means the walk stopped following the corpus.
const FOLLOWED_FLOOR: usize = 1000;

/// How many samples are read at once: a journal belongs to its thread.
const READERS: usize = 8;

/// A sample nests deeper than the stack a spawned thread is given.
const READER_STACK_BYTES: usize = 64 * 1024 * 1024;

/// What the finished bodies of some samples do.
#[derive(Default)]
struct Reading {
    bodies: usize,
    not_followed: usize,
    leaks: Vec<String>,
    second_releases: Vec<String>,
}

impl Reading {
    fn of(samples: &[(String, PathBuf)]) -> Self {
        let meta = support::stdlib_metadata();
        let mut reading = Reading::default();
        for (name, path) in samples {
            let program = support::parsed_pass_sample(name, path);
            let recording = recorder().expect("nothing else records on this thread");
            let (hir, _) = analyze_recovering(&program, AnalyzeOptions::with_stdlib(&meta));
            let read = hir.functions.iter().filter(|f| f.reads_as_written());
            reading.bodies += read.count();
            for line in recording.take() {
                if line.subject == Subject::FinalRelease {
                    reading.note(name, line.outcome, &line.detail);
                }
            }
        }
        reading
    }

    fn note(&mut self, sample: &str, outcome: Outcome, detail: &str) {
        let line = format!("  {sample}: {detail}");
        match outcome {
            Outcome::Declined(Blocker::BodyNotFollowed) => self.not_followed += 1,
            Outcome::Declined(Blocker::ReleasedTwice) => self.second_releases.push(line),
            Outcome::Declined(Blocker::NeverReleased) => self.leaks.push(line),
            other => panic!("the check files no such line: {other:?}"),
        }
    }

    fn and(mut self, other: Self) -> Self {
        self.bodies += other.bodies;
        self.not_followed += other.not_followed;
        self.leaks.extend(other.leaks);
        self.second_releases.extend(other.second_releases);
        self
    }
}

/// Read `samples` on [`READERS`] threads.
fn read_all(samples: &[(String, PathBuf)]) -> Reading {
    let share = samples.len().div_ceil(READERS);
    thread::scope(|scope| {
        let readers: Vec<_> = samples
            .chunks(share)
            .map(|share| {
                thread::Builder::new()
                    .stack_size(READER_STACK_BYTES)
                    .spawn_scoped(scope, || Reading::of(share))
                    .expect("a reader thread starts")
            })
            .collect();
        readers
            .into_iter()
            .map(|reader| reader.join().expect("a reader finishes its share"))
            .fold(Reading::default(), Reading::and)
    })
}

#[test]
fn test_corpus_no_finished_body_releases_a_value_twice() {
    let samples: Vec<_> = support::collect_samples()
        .into_iter()
        .filter(|(name, _)| support::expect_pass(name) == Some(true))
        .collect();
    let reading = read_all(&samples);

    println!(
        "{} bodies, {} not followed, {} leaks\n{}",
        reading.bodies,
        reading.not_followed,
        reading.leaks.len(),
        reading.leaks.join("\n")
    );
    let followed = reading.bodies - reading.not_followed;
    assert!(
        followed >= FOLLOWED_FLOOR,
        "only {followed} bodies were followed out of {}",
        reading.bodies
    );
    assert!(
        reading.second_releases.is_empty(),
        "a finished body releases a value twice:\n{}",
        reading.second_releases.join("\n")
    );
}

//! The run corpus, counted — every sample that runs releases exactly what it
//! allocates, unless it says why it does not.
//!
//! The sample corpus asserts exit codes. A **leak** does not change one: the
//! program answers correctly and returns, and nothing anywhere goes red. A
//! **double free** changes one only when it reaches the allocator and the
//! allocator happens to notice — a refcount lowered twice, a buffer handed
//! back through two different plans, and a free the allocator absorbs are all
//! invisible to it. So the corpus, which is the language's executable
//! contract, is silent about the half of memory management that is not
//! observable in an answer.
//!
//! This is that half, read off the counter the runtime already has, and it is
//! asked of **every** sample that declares `// EXPECTED_EXIT`. Balance is the
//! default because a leak nobody was looking for is found only where somebody
//! is looking: a sample has to opt *out*, on a line of its own, with the
//! reason —
//!
//! ```text
//! // ALLOC_UNBALANCED: a value held behind a trait is not released
//! ```
//!
//! The opt-outs are therefore an inventory of the leaks the compiler is known
//! to emit, and the inventory is held from both sides: [`UNBALANCED_CEILING`]
//! keeps it from growing, and a sample that carries the marker while its
//! counters meet fails, so a fix removes its markers in the same change.
//!
//! `// ALLOC_BALANCED` remains a line a sample may carry to say that balance
//! is what it is *about*; the sweep reads it as the default it already is, and
//! refuses a sample that carries both.
//!
//! What a count is worth, and what it is not: `allocs == frees` is a
//! **count**, not a pairing. It cannot see a program that frees the wrong
//! block as many times as it allocates. It sees every shortfall and every
//! excess, which is what a leak and a double free are, and that is the reading
//! this file is for.
//!
//! A sample that ends in a trap reports no tally and one whose allocations all
//! fold away reports a zero one; neither has anything to be unbalanced about.

use std::fs;
use std::path::{Path, PathBuf};

use axle_common::abi::alloc_report::{ALLOCS, FREES};

use super::alloc_stats::{build_sample_and_run, field, foreign_frees_of, is_tally_line};
use super::support::{collect_axle_files, expected_exit_code, workspace_root};
use crate::parallel::parallel_map;

/// The line a sample may carry to say balance is its subject.
const BALANCED_MARKER: &str = "// ALLOC_BALANCED";

/// The prefix of the line a sample carries to opt out, followed by its reason.
const UNBALANCED_MARKER: &str = "// ALLOC_UNBALANCED:";

/// How many samples may opt out.
///
/// The inventory of known leaks, as a number that only goes down: a change
/// that fixes a family lowers it by the samples it unmarks, and a change that
/// needs to raise it is adding a leak to the corpus and has to say so here.
const UNBALANCED_CEILING: usize = 46;

/// A floor on how many samples the sweep must count an allocation in.
///
/// Not a target — a refactor that quietly stops finding the corpus, or a
/// counter that stopped reporting, leaves a sweep green over nothing.
const COUNTED_FLOOR: usize = 500;

/// What a sample claims about its allocations.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Claim {
    /// Every allocation is released — what a sample claims by saying nothing.
    Balanced,
    /// Some allocation is not released, for the reason given.
    Unbalanced { reason: String },
}

/// A header that does not state one claim.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BadClaim {
    /// The opt-out carries no reason.
    NoReason,
    /// The sample carries both markers.
    Contradictory,
}

impl BadClaim {
    fn describe(self) -> &'static str {
        match self {
            BadClaim::NoReason => "`// ALLOC_UNBALANCED:` carries no reason",
            BadClaim::Contradictory => {
                "carries both `// ALLOC_BALANCED` and `// ALLOC_UNBALANCED:`"
            }
        }
    }
}

impl Claim {
    /// The claim `source` makes, read off lines of their own.
    ///
    /// Not a substring test: a sample may *mention* a marker in prose, and one
    /// swept in or out by its own commentary is judged on a claim it never
    /// made.
    fn of(source: &str) -> Result<Claim, BadClaim> {
        let says_balanced = source.lines().any(|line| line.trim() == BALANCED_MARKER);
        let reason = source
            .lines()
            .find_map(|line| line.trim().strip_prefix(UNBALANCED_MARKER))
            .map(str::trim);
        match (reason, says_balanced) {
            (None, _) => Ok(Claim::Balanced),
            (Some(_), true) => Err(BadClaim::Contradictory),
            (Some(""), false) => Err(BadClaim::NoReason),
            (Some(reason), false) => Ok(Claim::Unbalanced {
                reason: reason.to_string(),
            }),
        }
    }
}

/// The allocations and releases one stats build reported.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Tally {
    allocs: u64,
    frees: u64,
    /// Blocks handed to the allocator that it never gave out. An object of the arena
    /// freed by hand is one, and the two other counts still meet.
    foreign_frees: u64,
}

impl Tally {
    fn is_balanced(self) -> bool {
        self.allocs == self.frees
    }
}

/// What the sweep learned of one sample.
enum Reading {
    /// The header states no single claim.
    BadClaim(BadClaim),
    /// The sample does not build with the counter on.
    DidNotBuild,
    /// The build counted no allocation, or left without reporting.
    NothingCounted(Claim),
    /// The build reported a tally.
    Counted(Claim, Tally),
}

/// One sample the sweep runs.
struct Sample {
    /// Its path under the corpus root, for a failure line.
    name: String,
    path: PathBuf,
    source: String,
}

/// Every sample under `tests/samples/compile_pass` that the corpus runs.
fn run_samples() -> Vec<Sample> {
    let root = workspace_root().join("tests/samples/compile_pass");
    let mut samples: Vec<Sample> = collect_axle_files(&root)
        .into_iter()
        .filter_map(|path| {
            let source = fs::read_to_string(&path).ok()?;
            expected_exit_code(&source)?;
            let name = path
                .strip_prefix(&root)
                .unwrap_or(&path)
                .to_string_lossy()
                .replace('\\', "/");
            Some(Sample { name, path, source })
        })
        .collect();
    samples.sort_by(|a, b| a.name.cmp(&b.name));
    samples
}

/// The tally a stats build of the sample at `path` reported, `Ok(None)` when it
/// counted no allocation or left without reporting, `Err` when it did not
/// build.
fn tally_of(path: &Path, source: &str, tag: &str) -> Result<Option<Tally>, ()> {
    let (_, stderr) = build_sample_and_run(path, source, tag).ok_or(())?;
    let tally = stderr
        .lines()
        .find(|line| is_tally_line(line))
        .map(|report| Tally {
            allocs: field(report, ALLOCS),
            frees: field(report, FREES),
            foreign_frees: foreign_frees_of(&stderr),
        })
        .filter(|tally| tally.allocs > 0);
    Ok(tally)
}

/// Read one sample: its claim, then what its build counted.
fn read(indexed: &(usize, Sample)) -> Reading {
    let (index, sample) = indexed;
    let claim = match Claim::of(&sample.source) {
        Ok(claim) => claim,
        Err(bad) => return Reading::BadClaim(bad),
    };
    let tag = format!("balance_{index}");
    match tally_of(&sample.path, &sample.source, &tag) {
        Err(()) => Reading::DidNotBuild,
        Ok(None) => Reading::NothingCounted(claim),
        Ok(Some(tally)) => Reading::Counted(claim, tally),
    }
}

/// Why a reading fails the sweep, `None` when the sample holds its claim.
fn failure_of(reading: &Reading) -> Option<String> {
    match reading {
        Reading::BadClaim(bad) => Some(bad.describe().to_string()),
        Reading::DidNotBuild => Some("does not build with the allocation counter".to_string()),
        Reading::NothingCounted(Claim::Balanced) => None,
        Reading::NothingCounted(Claim::Unbalanced { .. }) => Some(
            "is marked `// ALLOC_UNBALANCED:` and counts no allocation: remove the marker"
                .to_string(),
        ),
        Reading::Counted(_, tally) if tally.foreign_frees > 0 => Some(format!(
            "frees {} block(s) the allocator never handed out",
            tally.foreign_frees
        )),
        Reading::Counted(Claim::Balanced, tally) => (!tally.is_balanced()).then(|| {
            format!(
                "{} allocations, {} releases",
                tally.allocs, tally.frees
            )
        }),
        Reading::Counted(Claim::Unbalanced { .. }, tally) => tally.is_balanced().then(|| {
            format!(
                "is marked `// ALLOC_UNBALANCED:` and releases all {} allocations: remove the marker",
                tally.allocs
            )
        }),
    }
}

/// Every run sample releases exactly what it allocates, or says why not.
#[test]
#[ignore = "whole-corpus sweep: builds every run sample with the allocation counter; run with `cargo test -p axle_cli --test integration -- --ignored`"]
fn every_run_sample_releases_what_it_allocates_or_says_why_not() {
    let samples: Vec<(usize, Sample)> = run_samples().into_iter().enumerate().collect();
    let readings = parallel_map(&samples, read);

    let counted = readings
        .iter()
        .filter(|reading| matches!(reading, Reading::Counted(..)))
        .count();
    assert!(
        counted >= COUNTED_FLOOR,
        "the sweep counted an allocation in {counted} of {} run sample(s) — it \
         would be green over almost nothing. Either the corpus was not found, \
         or the counter stopped reporting.",
        samples.len()
    );

    let opted_out: Vec<&str> = samples
        .iter()
        .filter(|(_, sample)| matches!(Claim::of(&sample.source), Ok(Claim::Unbalanced { .. })))
        .map(|(_, sample)| sample.name.as_str())
        .collect();
    assert!(
        opted_out.len() <= UNBALANCED_CEILING,
        "{} sample(s) carry `{UNBALANCED_MARKER}`, above the ceiling of \
         {UNBALANCED_CEILING}. The ceiling is the inventory of known leaks: a \
         new opt-out is a new leak, and raising the ceiling is the place to say \
         so.",
        opted_out.len()
    );

    let failures: Vec<String> = samples
        .iter()
        .zip(&readings)
        .filter_map(|((_, sample), reading)| {
            failure_of(reading).map(|why| format!("{}: {why}", sample.name))
        })
        .collect();
    assert!(
        failures.is_empty(),
        "{} sample(s) do not hold what they claim about their allocations. A \
         shortfall is a leak, an excess is a release too many — neither shows \
         in an exit code:\n{:#?}",
        failures.len(),
        failures
    );
}

/// The reading of the two markers.
mod claim {
    use super::{BadClaim, Claim};

    /// A sample that says nothing claims balance, and so does one that says so.
    #[test]
    fn test_claim_of_an_unmarked_sample_is_balanced() {
        assert_eq!(
            Claim::of("// EXPECTED_EXIT: 0\nfn main() : i32 { return 0; }\n"),
            Ok(Claim::Balanced)
        );
        assert_eq!(
            Claim::of("// EXPECTED_EXIT: 0\n// ALLOC_BALANCED\n"),
            Ok(Claim::Balanced)
        );
    }

    /// The opt-out is read as a line of its own, whitespace aside, with the
    /// reason that follows it.
    #[test]
    fn test_claim_of_an_opt_out_carries_its_reason() {
        assert_eq!(
            Claim::of("// EXPECTED_EXIT: 0\n  // ALLOC_UNBALANCED:  the task result leaks \n"),
            Ok(Claim::Unbalanced {
                reason: "the task result leaks".to_string()
            })
        );
    }

    /// An opt-out with nothing after the colon names no leak: it is refused,
    /// or the inventory fills with entries nobody can act on.
    #[test]
    fn test_claim_of_an_opt_out_without_a_reason_is_refused() {
        assert_eq!(
            Claim::of("// EXPECTED_EXIT: 0\n// ALLOC_UNBALANCED:\n"),
            Err(BadClaim::NoReason)
        );
        assert_eq!(
            Claim::of("// ALLOC_UNBALANCED:   \n"),
            Err(BadClaim::NoReason)
        );
    }

    /// A sample cannot claim both.
    #[test]
    fn test_claim_of_both_markers_is_refused() {
        assert_eq!(
            Claim::of("// ALLOC_BALANCED\n// ALLOC_UNBALANCED: something leaks\n"),
            Err(BadClaim::Contradictory)
        );
    }

    /// A sample that only *talks about* a marker makes no claim with it.
    #[test]
    fn test_claim_ignores_a_marker_mentioned_in_prose() {
        assert_eq!(
            Claim::of("// No `// ALLOC_UNBALANCED: x` line here, deliberately.\n"),
            Ok(Claim::Balanced)
        );
        assert_eq!(
            Claim::of("// ALLOC_BALANCED is what reads it, not the exit code.\n"),
            Ok(Claim::Balanced)
        );
    }
}

/// What a reading costs the sweep.
mod verdict {
    use super::{failure_of, Claim, Reading, Tally};

    fn opted_out() -> Claim {
        Claim::Unbalanced {
            reason: "a known leak".to_string(),
        }
    }

    const LEAKING: Tally = Tally {
        allocs: 3,
        frees: 2,
        foreign_frees: 0,
    };
    const BALANCED: Tally = Tally {
        allocs: 3,
        frees: 3,
        foreign_frees: 0,
    };
    const OVER_RELEASING: Tally = Tally {
        allocs: 3,
        frees: 4,
        foreign_frees: 0,
    };
    const FREEING_WHAT_IS_NOT_ITS_OWN: Tally = Tally {
        foreign_frees: 1,
        ..BALANCED
    };

    #[test]
    fn test_failure_of_an_unmarked_sample_names_a_shortfall_and_an_excess() {
        assert!(failure_of(&Reading::Counted(Claim::Balanced, LEAKING)).is_some());
        assert!(failure_of(&Reading::Counted(Claim::Balanced, OVER_RELEASING)).is_some());
        assert!(failure_of(&Reading::Counted(Claim::Balanced, BALANCED)).is_none());
    }

    /// No claim covers it: the counts meet, and memory is given back twice.
    #[test]
    fn test_failure_of_a_foreign_free_is_reported_under_either_claim() {
        for claim in [Claim::Balanced, opted_out()] {
            let reading = Reading::Counted(claim, FREEING_WHAT_IS_NOT_ITS_OWN);
            assert!(failure_of(&reading).is_some());
        }
    }

    /// The marker is an inventory entry, so one that no longer describes its
    /// sample is a failure: a fix has to take it out.
    #[test]
    fn test_failure_of_an_opt_out_that_balances_asks_for_its_removal() {
        assert!(failure_of(&Reading::Counted(opted_out(), BALANCED)).is_some());
        assert!(failure_of(&Reading::NothingCounted(opted_out())).is_some());
        assert!(failure_of(&Reading::Counted(opted_out(), LEAKING)).is_none());
    }

    #[test]
    fn test_failure_of_a_sample_that_counts_nothing_is_none() {
        assert!(failure_of(&Reading::NothingCounted(Claim::Balanced)).is_none());
    }

    #[test]
    fn test_failure_of_a_sample_that_does_not_build_is_reported() {
        assert!(failure_of(&Reading::DidNotBuild).is_some());
    }
}

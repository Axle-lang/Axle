//! What the finished body releases, read after every pass that rewrites one.
//!
//! `drop_insertion` files at most one release per storage while it walks a body.
//! The body then changes: a callee is inlined with its releases, a release is
//! upgraded. This check reads what came out, from the storages the body *makes*
//! and never from what a pass decided about them, so it cannot repeat a pass's
//! mistake.
//!
//! | It reads | It answers |
//! |---|---|
//! | a statement that releases what every path released before it | the program is refused: it would free a value twice |
//! | a storage no path gives back | a journal line: a leak corrupts nothing |
//! | a body it did not follow | a journal line |
//!
//! Each is filed on [`Subject::FinalRelease`].
//!
//! # Which way it errs
//!
//! Towards silence. What it files happens on every path; a drop flag, a name two
//! paths fill differently and a construct with no rule are accused of nothing.
//!
//! Entry: the program between the last rewrite and the analyses. Exit: journal
//! lines, an internal error per second release, and the program untouched.

mod effects;
mod solve;
#[cfg(test)]
mod tests;

use axle_hir::program::{HirFunction, HirProgram};

use axle_sema_decisions::{self as decisions, Blocker, Decision, Outcome, Subject};
use axle_sema_facts::cfg::descent::descend;
use axle_sema_facts::ownership::retention::OwnershipFacts;

use crate::hir_analyses::memory::{CalleeReturns, ProgramCallees};
use crate::SemanticError;

use effects::{EffectWalk, Place};
use solve::{Extent, Finding};

/// One thing wrong with a body, and where.
struct Misdeed {
    finding: Finding,
    place: Place,
}

/// Read every body this build decided the releases of, and refuse a second release.
pub(crate) fn check(program: &HirProgram, errors: &mut Vec<SemanticError>) {
    let facts = OwnershipFacts::build(program);
    let callees = ProgramCallees::solved_returns(program, &facts);
    for function in program.functions.iter().filter(|f| f.reads_as_written()) {
        match misdeeds(function, callees.returns()) {
            Some(found) => {
                found.iter().for_each(|misdeed| misdeed.note(function));
                errors.extend(found.iter().filter_map(Misdeed::refusal));
            }
            None => note_unread(function),
        }
    }
}

/// What `function` does wrong on every path, or `None` when part of its body was
/// not followed, or when a finding names a place the walk did not record.
fn misdeeds(function: &HirFunction, returns: CalleeReturns<'_>) -> Option<Vec<Misdeed>> {
    let mut walk = EffectWalk::new(function, returns);
    let cfg = descend(&function.body, &mut walk)?;
    let places = walk.into_places()?;
    let extent = Extent {
        names: function.locals.len(),
        sites: places.site_count(),
    };
    let found = solve::findings(&cfg, extent)?;
    found
        .into_iter()
        .map(|finding| {
            let place = places.of(finding)?;
            Some(Misdeed { finding, place })
        })
        .collect()
}

impl Misdeed {
    fn refusal(&self) -> Option<SemanticError> {
        match self.finding {
            Finding::ReleasedTwice { .. } => {
                Some(SemanticError::value_released_twice(self.place.span))
            }
            Finding::NeverReleased { .. } => None,
        }
    }

    fn note(&self, function: &HirFunction) {
        let (blocker, what) = match self.finding {
            Finding::NeverReleased { .. } => (
                Blocker::NeverReleased,
                "makes a value that no path gives back",
            ),
            Finding::ReleasedTwice { .. } => (
                Blocker::ReleasedTwice,
                "releases a value that every path released before it",
            ),
        };
        decisions::record(|| Decision {
            pass: "final_exit",
            function: Some(function.id),
            node: self.place.node,
            subject: Subject::FinalRelease,
            outcome: Outcome::Declined(blocker),
            detail: format!("`{}` {what}, at {}", function.name, self.place.span),
        });
    }
}

fn note_unread(function: &HirFunction) {
    decisions::record(|| Decision {
        pass: "final_exit",
        function: Some(function.id),
        node: None,
        subject: Subject::FinalRelease,
        outcome: Outcome::Declined(Blocker::BodyNotFollowed),
        detail: format!("the releases of `{}` were not read back", function.name),
    });
}

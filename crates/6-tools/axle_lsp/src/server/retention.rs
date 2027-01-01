//! Which documents may keep the program they were analysed with.
//!
//! A file the project's entry does not reach is analysed as a unit of its own, and
//! that unit holds the whole project again. Twenty such files left open are twenty
//! copies of it, so the number of programs is bounded: the documents asked about
//! last keep theirs, and the others give them up. A released document still shows
//! its diagnostics and its colours, and is analysed again at the first question
//! asked inside it.
//!
//! Entry: what each open document holds. Exit: the documents to release.

use std::cmp::Reverse;
use std::collections::HashSet;

use tower_lsp::lsp_types::Url;

/// How many programs the open documents keep between them: a file broken mid-edit
/// needs the last one that parsed beside its own, and two files side by side need
/// one each.
pub(crate) const KEPT_PROGRAMS: usize = 2;

/// Identity of a program in memory; two documents of one project hold the same.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) struct ProgramKey {
    pub(crate) address: usize,
}

/// What one open document holds.
#[derive(Debug)]
pub(crate) struct Holding {
    pub(crate) uri: Url,
    pub(crate) programs: Vec<ProgramKey>,
    /// When the author last asked something inside it; a later moment is greater.
    pub(crate) last_question: u64,
}

/// The documents whose programs do not fit in [`KEPT_PROGRAMS`], the ones asked
/// about last being served first. The very first keeps what it holds whatever that
/// is: it is the one on screen.
pub(crate) fn to_release(mut holdings: Vec<Holding>) -> Vec<Url> {
    holdings.retain(|holding| !holding.programs.is_empty());
    holdings.sort_by_key(|holding| Reverse(holding.last_question));
    let mut kept = HashSet::new();
    let mut released = Vec::new();
    for holding in holdings {
        let mut with_it = kept.clone();
        with_it.extend(holding.programs);
        match kept.is_empty() || with_it.len() <= KEPT_PROGRAMS {
            true => kept = with_it,
            false => released.push(holding.uri),
        }
    }
    released
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(name: &str) -> Url {
        Url::parse(&format!("file:///project/{name}.axle")).expect("a file URL")
    }

    fn holding(name: &str, programs: &[usize], last_question: u64) -> Holding {
        Holding {
            uri: file(name),
            programs: programs
                .iter()
                .map(|address| ProgramKey { address: *address })
                .collect(),
            last_question,
        }
    }

    #[test]
    fn test_to_release_keeps_every_document_of_one_shared_program() {
        let holdings = (0..30)
            .map(|n| holding(&format!("f{n}"), &[1], n))
            .collect();
        assert!(to_release(holdings).is_empty());
    }

    #[test]
    fn test_to_release_gives_up_the_documents_asked_about_longest_ago() {
        let holdings = (0..6)
            .map(|n| holding(&format!("f{n}"), &[n as usize], n))
            .collect();
        let released = [file("f3"), file("f2"), file("f1"), file("f0")];
        assert_eq!(to_release(holdings), released);
    }

    #[test]
    fn test_to_release_never_takes_the_document_on_screen() {
        let holdings = vec![holding("a", &[1, 2, 3, 4, 5], 9), holding("b", &[6], 1)];
        assert_eq!(to_release(holdings), [file("b")]);
    }

    #[test]
    fn test_to_release_a_document_without_a_program_is_left_alone() {
        let mut holdings: Vec<Holding> =
            (1..=KEPT_PROGRAMS).map(|n| holding("x", &[n], 9)).collect();
        holdings.push(holding("waiting", &[], 0));
        assert!(to_release(holdings).is_empty());
    }
}

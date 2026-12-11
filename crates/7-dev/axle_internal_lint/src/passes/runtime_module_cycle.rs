//! `axle_runtime`'s top-level modules import one another one way.
//!
//! The compiler accepts two modules that name each other, so nothing stops a
//! seam from growing a return edge: the module a reader opens to learn what a
//! callee needs is then the callee's own dependent, and neither can be read,
//! moved or tested without the other. This rule refuses a new mutual pair.
//!
//! A cycle through three or more modules is outside it.
//!
//! # The allowlist is debt
//!
//! A pair the crate holds is listed in [`LISTED`] with the reason it exists.
//! The list only shrinks: a listed pair no code names is reported, so a removed
//! edge cannot stand in the list as a licence for its return. The graph itself
//! — module ownership, edges, what is production — is [`ModuleGraph`]'s.

use std::path::PathBuf;

use super::module_graph::{CrateDir, ModuleGraph};
use super::Pass;
use crate::axle_corpus::RUNTIME_CRATE;
use crate::corpus::Corpus;
use crate::report::{Finding, Report, Rule};

/// The crate this rule reads.
const RUNTIME: CrateDir = CrateDir {
    path: RUNTIME_CRATE,
};

/// A mutual pair the crate holds, with why the two need one another. The lesser
/// name is `first`.
pub struct ListedPair {
    pub first: &'static str,
    pub second: &'static str,
    pub reason: &'static str,
}

/// The pairs, one row each. A row is debt, not policy.
const LISTED: &[ListedPair] = &[
    ListedPair {
        first: "coro",
        second: "coro_scheduler",
        reason: "the scheduler resumes coroutines, and a coroutine files itself ready with the scheduler",
    },
    ListedPair {
        first: "coro",
        second: "io_poller",
        reason: "an IO future arms on the poller, whose interest and handle types are the coroutine's",
    },
    ListedPair {
        first: "coro",
        second: "spawn_args",
        reason: "the scheduler tears a coroutine frame down through the block owner, whose slot descriptor is the coroutine's",
    },
    ListedPair {
        first: "coro",
        second: "task_table",
        reason: "the table holds coroutine rows and coroutine creation files them",
    },
    ListedPair {
        first: "coro_scheduler",
        second: "thread",
        reason: "the scheduler files into the thread's task table, and a thread body captures its pending raise through the scheduler",
    },
    ListedPair {
        first: "exception",
        second: "marshal",
        reason: "a raised exception's message is a marshalled string, and marshal's raising helpers build the exception",
    },
    ListedPair {
        first: "os_thread",
        second: "profile",
        reason: "creating a thread primes the profiler's destination while one thread exists, and the profiler's writer is a thread",
    },
    ListedPair {
        first: "thread",
        second: "thread_teardown",
        reason: "a thread body ends by calling teardown, which drops the thread's task registry",
    },
];

/// The runtime's module graph has no mutual pair beyond the listed ones.
pub struct RuntimeModuleCycle {
    listed: &'static [ListedPair],
}

impl RuntimeModuleCycle {
    /// The rule against the crate's own list, [`LISTED`].
    pub const fn new() -> Self {
        Self { listed: LISTED }
    }

    /// The rule against another list — how a test judges a fixture against the
    /// pairs it was written with rather than the crate's.
    pub const fn listing(listed: &'static [ListedPair]) -> Self {
        Self { listed }
    }

    /// Whether the pair `(a, b)`, lesser first, has a row.
    fn is_listed(&self, a: &str, b: &str) -> bool {
        self.listed
            .iter()
            .any(|row| row.first == a && row.second == b)
    }
}

impl Default for RuntimeModuleCycle {
    fn default() -> Self {
        Self::new()
    }
}

impl Pass for RuntimeModuleCycle {
    fn rule(&self) -> Rule {
        Rule::RuntimeModuleCycle
    }

    fn run(&self, corpus: &Corpus, report: &mut Report) {
        let Some(graph) = ModuleGraph::of(corpus, RUNTIME) else {
            report.push(unread(
                "the crate root was not read",
                "this rule reads the module tree from `lib.rs`; without it nothing was checked",
            ));
            return;
        };
        for file in &graph.unreached {
            report.push(Finding {
                rule: Rule::RuntimeModuleCycle,
                file: file.clone(),
                line: 0,
                found: "a file the module tree from lib.rs does not reach".to_string(),
                remedy: "declare it with `mod` in the module that owns it, or delete it: \
                         its imports were not read, and a graph that silently reads part \
                         of the crate certifies the rest"
                    .to_string(),
            });
        }
        for module in &graph.globbed {
            report.push(unread(
                &format!("the crate root imports `{module}::*`"),
                "name what the root brings up: a `crate::Name` reaching a module \
                 through a glob is an edge this rule cannot see",
            ));
        }
        if graph.modules.len() < 2 || graph.scanned == 0 {
            report.push(unread(
                "the module graph is empty",
                "a rule that reads nothing certifies nothing",
            ));
            return;
        }

        let found = graph.mutual_pairs();
        for ((a, b), site) in &found {
            if self.is_listed(a, b) {
                continue;
            }
            report.push(Finding {
                rule: Rule::RuntimeModuleCycle,
                file: site.file.clone(),
                line: site.line,
                found: format!("`{a}` and `{b}` name each other"),
                remedy: "break the return edge — move what both need into a module under \
                         the two, or hand the value in — rather than listing the pair"
                    .to_string(),
            });
        }
        for row in self.listed {
            if found.contains_key(&(row.first.to_string(), row.second.to_string())) {
                continue;
            }
            report.push(Finding {
                rule: Rule::RuntimeModuleCycle,
                file: PathBuf::from(RUNTIME.root_file()),
                line: 0,
                found: format!(
                    "`{}<->{}` is listed but no code names the pair ({})",
                    row.first, row.second, row.reason
                ),
                remedy: "delete the row from `LISTED`: the list only shrinks, and a stale \
                         row is a licence for the edge's return"
                    .to_string(),
            });
        }
    }
}

/// A finding that the rule had nothing to read.
fn unread(found: &str, remedy: &str) -> Finding {
    Finding {
        rule: Rule::RuntimeModuleCycle,
        file: PathBuf::from(RUNTIME.root_file()),
        line: 0,
        found: found.to_string(),
        remedy: remedy.to_string(),
    }
}

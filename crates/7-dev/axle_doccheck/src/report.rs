//! What a check produces, and how it reaches a reader.
//!
//! A finding is not "something looks wrong": it is a **claim about a written
//! reference**, carrying where it sits, what it says, and what would make it
//! true. The last field separates a gate people fix from a gate people
//! silence — a reader told only that a path does not exist still has to go
//! find the spelling that does.
//!
//! Findings are ordered by `(rule, file, line)` so two runs over the same tree
//! print the same report: a diffable output is what lets CI show *what
//! changed* rather than *that something is wrong*.

use std::fmt::Write as _;
use std::path::Path;

use serde::Serialize;

use crate::coverage::Coverage;
use crate::mesh::Mesh;

/// The check that produced a finding. Stable strings — they are the key an
/// exception entry is written against, so renaming one silently reactivates
/// every exception that named it (the fixtures pin the spelling).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Rule {
    /// A markdown link whose target file or directory does not exist.
    DeadLink,
    /// A link that climbs out of its page's tree with `..` where the path from
    /// the repository root says the same thing and survives a page move.
    ClimbingLink,
    /// A `page.md#anchor` link whose heading does not exist on that page.
    DeadAnchor,
    /// A `§"Title"` reference naming a section the page it points at does not
    /// carry.
    DeadSection,
    /// A `path/file.rs:120` reference to a line the file does not reach.
    DeadLineRef,
    /// A backticked repository path that does not exist.
    DeadPath,
    /// A backticked identifier from a closed namespace that nothing declares.
    UnknownSymbol,
    /// A backticked Rust path into the workspace whose module or item does
    /// not exist.
    UnknownModulePath,
    /// A generated module inventory whose rows disagree with the tree it
    /// counts.
    StaleInventory,
}

impl Rule {
    /// The name used in `tools/doccheck.toml` and in the report.
    pub fn key(self) -> &'static str {
        match self {
            Rule::DeadLink => "dead-link",
            Rule::ClimbingLink => "climbing-link",
            Rule::DeadAnchor => "dead-anchor",
            Rule::DeadSection => "dead-section",
            Rule::DeadLineRef => "dead-line-ref",
            Rule::DeadPath => "dead-path",
            Rule::UnknownSymbol => "unknown-symbol",
            Rule::UnknownModulePath => "unknown-module-path",
            Rule::StaleInventory => "stale-inventory",
        }
    }

    /// Every rule, so `--list-rules` and the exception validator enumerate
    /// rather than carry a hand-kept copy.
    pub const ALL: [Rule; 9] = [
        Rule::DeadLink,
        Rule::ClimbingLink,
        Rule::DeadAnchor,
        Rule::DeadSection,
        Rule::DeadLineRef,
        Rule::DeadPath,
        Rule::UnknownSymbol,
        Rule::UnknownModulePath,
        Rule::StaleInventory,
    ];
}

/// One broken reference: where it is written, what it says, and the repair.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize)]
pub struct Finding {
    pub rule: Rule,
    /// Repository-relative, forward-slashed, so the report is identical on
    /// every platform and a CI log can be pasted into an editor.
    pub file: String,
    pub line: usize,
    /// The reference exactly as the page writes it.
    pub wrote: String,
    /// What would make it true. Empty only when nothing can be suggested.
    pub fix: String,
}

impl Finding {
    pub fn new(rule: Rule, file: &str, line: usize, wrote: &str, fix: String) -> Self {
        Self {
            rule,
            file: file.to_string(),
            line,
            wrote: wrote.to_string(),
            fix,
        }
    }
}

/// The full result of a run: the findings plus the two health readings, which
/// are reported whether or not anything failed — a tree with no dead links can
/// still be a tree nothing points at.
#[derive(Debug, Default, Serialize)]
pub struct Report {
    pub findings: Vec<Finding>,
    pub mesh: Option<Mesh>,
    pub coverage: Option<Coverage>,
    /// Exception entries that matched nothing this run — a silenced finding
    /// that no longer exists is an exception nobody will ever remove.
    pub stale_exceptions: Vec<String>,
    /// Pages scanned. A zero here means the run proved nothing, so it is
    /// surfaced rather than reading as a clean tree.
    pub pages_scanned: usize,
    pub references_checked: usize,
    /// Did the closed namespaces come back with anything in them? A run whose
    /// universe is empty decides every symbol against nothing, so its silence
    /// means the opposite of what a reader takes it for.
    pub universe_populated: bool,
    /// Exception entries declared. Surfaced so a run over a tree with an
    /// unreadable allowlist does not read the same as one with none.
    pub exceptions_declared: usize,
    /// Whether `git` could be run to list the untracked paths. Without it every
    /// existence check reads this disk, whose untracked files no checkout has.
    pub git_ran: bool,
}

impl Report {
    /// True when the run found nothing to fix. Stale exceptions count: they
    /// are the mechanism rotting, which is the failure this tool exists to
    /// prevent one level up. So does a vacuous run — see
    /// [`Self::proved_something`] — and a run that could not ask git what it
    /// does not track, whose answers are this machine's.
    pub fn is_clean(&self) -> bool {
        self.proved_something()
            && self.git_ran
            && self.findings.is_empty()
            && self.stale_exceptions.is_empty()
    }

    /// Did this run decide anything at all?
    ///
    /// A gate that examined nothing prints exactly what a clean tree prints,
    /// and the two are told apart only here: no page, no reference, or an
    /// empty universe means the roots moved or the compiler's namespaces
    /// stopped being findable — not that the docs are true. Renaming a
    /// documentation tree is precisely how that happens, and it must fail the
    /// run instead of passing it in silence.
    pub fn proved_something(&self) -> bool {
        self.pages_scanned > 0 && self.references_checked > 0 && self.universe_populated
    }

    /// Human-facing rendering, grouped by rule then by page.
    pub fn render(&self) -> String {
        let mut out = String::new();
        let _ = writeln!(
            out,
            "axle_doccheck — {} pages, {} references checked, {} exceptions",
            self.pages_scanned, self.references_checked, self.exceptions_declared
        );
        if self.pages_scanned == 0 || self.references_checked == 0 {
            let _ = writeln!(
                out,
                "\n  NOTHING SCANNED — this run proved nothing. Check the roots."
            );
            return out;
        }
        if !self.git_ran {
            let _ = writeln!(
                out,
                "\n  GIT NOT RUN — `git` could not be started, so paths were checked \
                 against this disk, untracked files included. Put git on the PATH."
            );
        }
        if !self.universe_populated {
            let _ = writeln!(
                out,
                "\n  EMPTY UNIVERSE — the compiler's closed namespaces came back with \
                 nothing, so no symbol was decided against anything."
            );
        }
        for rule in Rule::ALL {
            let hits: Vec<&Finding> = self.findings.iter().filter(|f| f.rule == rule).collect();
            if hits.is_empty() {
                continue;
            }
            let _ = writeln!(out, "\n── {} ({}) ──", rule.key(), hits.len());
            for f in hits {
                let _ = writeln!(out, "  {}:{}", f.file, f.line);
                let _ = writeln!(out, "      wrote : {}", f.wrote);
                if !f.fix.is_empty() {
                    let _ = writeln!(out, "      fix   : {}", f.fix);
                }
            }
        }
        if !self.stale_exceptions.is_empty() {
            let _ = writeln!(
                out,
                "\n── stale exceptions ({}) ──\n  Each silences a problem that no longer exists: drop it from tools/doccheck.toml.",
                self.stale_exceptions.len()
            );
            for e in &self.stale_exceptions {
                let _ = writeln!(out, "  {e}");
            }
        }
        if let Some(m) = &self.mesh {
            let _ = write!(out, "\n{}", m.render());
        }
        if let Some(c) = &self.coverage {
            let _ = write!(out, "\n{}", c.render());
        }
        if self.is_clean() {
            let _ = writeln!(out, "\nOK — no broken reference.");
        }
        out
    }
}

/// Repository-relative, forward-slashed path for a report line.
pub fn rel(root: &Path, p: &Path) -> String {
    p.strip_prefix(root)
        .unwrap_or(p)
        .to_string_lossy()
        .replace('\\', "/")
}

//! The allowlist — and the reason it is allowed to rot only once.
//!
//! An exception file is where a checker goes to die: entries accumulate, the
//! problems they silence get fixed, and what remains is a list nobody dares
//! delete because nobody can tell which lines still do anything. So every
//! entry carries two obligations. It states **why** — a silenced finding with
//! no justification is indistinguishable from an omission — and it is
//! **tracked**: an entry that matched nothing during a run is reported as
//! stale and fails the run exactly like a broken reference does.
//!
//! ```toml
//! [[allow]]
//! rule  = "dead-link"
//! value = "../generated/*"
//! file  = "docs/internal/north-star.md"   # optional: any page when omitted
//! why   = "A page generated outside the repository, so nothing here resolves it."
//! ```

use std::cell::Cell;
use std::fs;
use std::path::Path;

use serde::Deserialize;

use crate::report::Rule;

/// One silenced finding.
#[derive(Debug, Deserialize)]
pub struct Entry {
    /// The rule key, as [`Rule::key`] spells it.
    pub rule: String,
    /// The reference text this entry silences, matched exactly — or, when it
    /// ends in `*`, as a prefix. The glob exists for one shape only: a whole
    /// *class* of references that share a cause, where a per-entry list would
    /// carry the same justification ninety-nine times and hide the class.
    pub value: String,
    /// Restrict the exception to one page. Absent means every page.
    #[serde(default)]
    pub file: Option<String>,
    /// Why this reference is allowed to be unresolvable.
    pub why: String,
    #[serde(skip)]
    used: Cell<bool>,
}

#[derive(Debug, Default, Deserialize)]
struct File {
    #[serde(default)]
    allow: Vec<Entry>,
}

/// The parsed allowlist, plus the usage tracking that keeps it honest.
#[derive(Debug, Default)]
pub struct Exceptions {
    entries: Vec<Entry>,
    /// Entries whose `rule` names no check, and the parse error of a file that
    /// could not be read at all — reported rather than ignored, because a
    /// misspelled rule silences nothing and looks like it does, and an
    /// unparseable file silences *everything* while looking like an empty one.
    unknown_rules: Vec<String>,
}

impl Exceptions {
    /// Load from `path`. A missing file is an empty allowlist, which is the
    /// correct reading: no exceptions declared. A file that exists and does
    /// not parse is not — the entries it meant to carry are gone, and only the
    /// error says so.
    pub fn load(path: &Path) -> Self {
        let Ok(text) = fs::read_to_string(path) else {
            return Self::default();
        };
        let parsed: File = match toml::from_str(&text) {
            Ok(parsed) => parsed,
            Err(e) => {
                return Self {
                    entries: Vec::new(),
                    unknown_rules: vec![format!("{} is unreadable — {e}", path.display())],
                }
            }
        };
        let known: Vec<&str> = Rule::ALL.iter().map(|r| r.key()).collect();
        let unknown_rules = parsed
            .allow
            .iter()
            .filter(|e| !known.contains(&e.rule.as_str()))
            .map(|e| format!("{} (unknown rule \"{}\")", e.value, e.rule))
            .collect();
        Self {
            entries: parsed.allow,
            unknown_rules,
        }
    }

    /// Is this finding silenced? Records the match, so an entry that never
    /// answers `true` can be reported as stale afterwards.
    pub fn permits(&self, rule: Rule, file: &str, value: &str) -> bool {
        let hit = self.entries.iter().find(|e| {
            e.rule == rule.key()
                && matches_value(&e.value, value)
                && e.file.as_deref().is_none_or(|f| f == file)
        });
        match hit {
            Some(e) => {
                e.used.set(true);
                true
            }
            None => false,
        }
    }

    /// Entries that silenced nothing this run, plus any that named a rule
    /// this tool does not have. Both mean the file is describing a world that
    /// no longer exists, which is the failure the tool exists to prevent.
    pub fn stale(&self) -> Vec<String> {
        let mut out: Vec<String> = self
            .entries
            .iter()
            .filter(|e| !e.used.get())
            .map(|e| format!("{} / {}", e.rule, e.value))
            .collect();
        out.extend(self.unknown_rules.iter().cloned());
        out.sort();
        out
    }

    /// How many entries were declared — surfaced so a run over a tree with an
    /// unreadable allowlist does not read the same as one with none.
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// No entry declared at all — which a tree with nothing to silence and a
    /// tree whose allowlist failed to parse both reach, so [`Self::stale`] is
    /// what tells them apart.
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

/// Exact, or prefix when the pattern ends in `*`.
fn matches_value(pattern: &str, value: &str) -> bool {
    match pattern.strip_suffix('*') {
        Some(prefix) => value.starts_with(prefix),
        None => pattern == value,
    }
}

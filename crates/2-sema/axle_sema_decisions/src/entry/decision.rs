//! One line of the journal: the site a pass looked at and what it concluded.
//!
//! Built by the pass inside the closure it hands to `record`, so a run with no
//! recorder never builds one.

use axle_hir_core::ids::{FunctionId, HirNodeId};

use super::{Outcome, Subject};

/// What a pass concluded at one site.
#[derive(Debug, Clone)]
pub struct Decision {
    /// The pass, spelled as its schedule label so a journal line and a
    /// schedule row read as the same thing.
    pub pass: &'static str,
    /// The function the site belongs to, when the pass knows it.
    pub function: Option<FunctionId>,
    /// The HIR node the decision is about, when the pass knows it.
    ///
    /// Typed, and not the `u32` it is spelled as inside: the two fields sit
    /// side by side and every consumer that places a decision reads one against
    /// a set built from the other. A pass that files an index of its own — a
    /// CFG node, a sequence number — under this name is answering a different
    /// question in the same words, and the reader is told the wrong site with
    /// no sign anything went wrong.
    pub node: Option<HirNodeId>,
    /// What was being decided. The axis, not the verdict — and a closed
    /// enumeration, because a misspelled axis files a verdict no query
    /// returns and no reader misses.
    pub subject: Subject,
    /// The verdict.
    pub outcome: Outcome,
    /// The obligation as it was posed, or what was missing. Free text because
    /// it carries terms and numbers a type cannot enumerate; the *classifying*
    /// part is `outcome`.
    pub detail: String,
}

impl Decision {
    /// Whether the line opens by naming the binding `name`, the form a verdict
    /// about a name rather than a node is written in.
    pub fn is_about_name(&self, name: &str) -> bool {
        self.detail
            .strip_prefix('`')
            .and_then(|rest| rest.strip_prefix(name))
            .is_some_and(|rest| rest.starts_with('`'))
    }
}

#[cfg(test)]
mod tests {
    use axle_hir_core::stamp::Reason;

    use super::*;

    fn line(detail: &str) -> Decision {
        Decision {
            pass: "drop_insertion",
            function: None,
            node: None,
            subject: Subject::NameRelease,
            outcome: Outcome::Applied(Reason::Conservative),
            detail: detail.to_string(),
        }
    }

    #[test]
    fn test_is_about_name_matches_the_whole_leading_name_only() {
        assert!(line("`n` holds storage").is_about_name("n"));
        assert!(!line("`nn` holds storage").is_about_name("n"));
        assert!(!line("`n` holds storage").is_about_name("nn"));
        assert!(!line("leaves `n` alone").is_about_name("n"));
    }
}

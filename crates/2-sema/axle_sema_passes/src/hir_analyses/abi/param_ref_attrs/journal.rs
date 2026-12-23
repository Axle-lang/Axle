//! The decision journal's record of each attribute `param_ref_attrs` weighs.
//!
//! Entry: a parameter's [`RefClaims`] and the site they were reached at. Exit:
//! one line per attribute asked of a pointer parameter: the rule that earned it,
//! or the first premise it lacked. A parameter that is not a pointer, and an
//! attribute that is not about the parameter (`writeonly` of one the body never
//! writes), are not candidates and file nothing, as does a native or machine
//! function, which the pass does not walk.

use axle_hir_core::stamp::Reason;

use axle_sema_decisions::{record, Blocker, Decision, Outcome, Subject};

use super::verdict::{Claim, Lack, ParamSite, RefClaims};

const PASS: &str = "param_ref_attrs";

/// The three attributes, in the order their lines are filed.
#[derive(Debug, Clone, Copy)]
enum RefAttribute {
    Readonly,
    Writeonly,
    Nocapture,
}

impl RefAttribute {
    fn label(self) -> &'static str {
        match self {
            RefAttribute::Readonly => "readonly",
            RefAttribute::Writeonly => "writeonly",
            RefAttribute::Nocapture => "nocapture",
        }
    }

    fn reason(self) -> Reason {
        match self {
            RefAttribute::Readonly => Reason::NoWriteThroughAndNoEscape,
            RefAttribute::Writeonly => Reason::WriteOnlyNoRead,
            RefAttribute::Nocapture => Reason::ProvenNonEscaping,
        }
    }

    fn held_words(self) -> &'static str {
        match self {
            RefAttribute::Readonly => {
                "the body writes nothing through the parameter, and no copy of its pointer outlives the call"
            }
            RefAttribute::Writeonly => {
                "every access through the parameter is a direct write, and no read observes what was there"
            }
            RefAttribute::Nocapture => "no copy of the pointer outlives the call",
        }
    }
}

impl RefClaims {
    /// File one line for each attribute asked of the parameter at `site`.
    pub(super) fn file(&self, site: &ParamSite<'_>) {
        site.file_claim(RefAttribute::Readonly, self.readonly);
        site.file_claim(RefAttribute::Writeonly, self.writeonly);
        site.file_claim(RefAttribute::Nocapture, self.nocapture);
    }
}

impl ParamSite<'_> {
    fn file_claim(&self, attribute: RefAttribute, claim: Option<Claim>) {
        let Some(claim) = claim else {
            return;
        };
        record(|| {
            let (outcome, words) = match claim {
                Claim::Held => (
                    Outcome::Applied(attribute.reason()),
                    attribute.held_words().to_string(),
                ),
                Claim::Lacks(lack) => {
                    let (blocker, words) = lack.blocker();
                    (Outcome::Declined(blocker), words)
                }
            };
            Decision {
                pass: PASS,
                function: Some(self.function),
                node: None,
                subject: Subject::ParameterAbi,
                outcome,
                detail: format!(
                    "`{}` parameter `{}` {}: {}",
                    self.function_name,
                    self.parameter,
                    attribute.label(),
                    words
                ),
            }
        });
    }
}

impl Lack {
    fn blocker(self) -> (Blocker, String) {
        match self {
            Lack::PassedMutable => (
                Blocker::ParameterPassedMutable,
                "the parameter is `mut`: it is the caller's own value, which the body may write whole or hand to a writer the walk does not see"
                    .to_string(),
            ),
            Lack::WrittenInBody => (
                Blocker::ParameterWrittenInBody,
                "a write roots at the parameter".to_string(),
            ),
            Lack::ReadInBody => (
                Blocker::ParameterReadInBody,
                "the body reads through the parameter, or writes deeper than a direct store, which loads an intermediate pointer"
                    .to_string(),
            ),
            Lack::Retained(channel) => (
                Blocker::ParameterRetainsReference,
                format!("a copy of the pointer outlives the call: {}", channel.describe()),
            ),
            Lack::DynamicArray => (
                Blocker::DynamicArrayLengthHeaderIsRead,
                "a dynamic array's bounds guard loads its length header through the pointer"
                    .to_string(),
            ),
            Lack::TypeHasNoCaptureGuarantee => (
                Blocker::ParameterTypeHasNoCaptureGuarantee,
                "an array, function value, future or raw pointer, whose capture the attribute would misstate"
                    .to_string(),
            ),
        }
    }
}

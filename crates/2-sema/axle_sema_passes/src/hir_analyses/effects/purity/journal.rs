//! The decision journal's record of each function `purity` classifies.
//!
//! Entry: the [`Classification`] of one user body, or the whitelist's answer for
//! one native declaration. Exit: one line under the function — the rule its
//! memory effect was proven under, or the first premise the body lacked. Every
//! user body and every native declaration is a candidate, so none is skipped:
//! an `Unknown` effect and a function never classified read the same in the
//! table, and this line is what tells them apart.

use axle_hir_core::ids::{FunctionId, HirNodeId};
use axle_hir_core::stamp::Reason;
use axle_hir_core::verdict::PurityInfo;

use axle_hir::program::HirFunction;

use axle_sema_decisions::{record, Blocker, Decision, Outcome, Subject};

use super::finding::{Classification, ExpressionShape, Finding, Proof, Taint};
use super::native_purity;
use super::PASS_NAME;

impl Classification {
    /// File the finding under the function `function`.
    pub(super) fn file(&self, function: FunctionId) {
        record(|| {
            let (outcome, node, detail) = match self.finding {
                Finding::Proven(proof) => (
                    Outcome::Applied(proof.reason()),
                    None,
                    format!("{}; {}", proof.words(), self.claim_words()),
                ),
                Finding::Refused(taint) => {
                    let (blocker, detail) = taint.blocker();
                    (Outcome::Declined(blocker), taint.node(), detail)
                }
            };
            Decision {
                pass: PASS_NAME,
                function: Some(function),
                node,
                subject: Subject::MemoryEffect,
                outcome,
                detail,
            }
        });
    }

    fn claim_words(&self) -> &'static str {
        match (self.no_free, self.no_sync) {
            (true, true) => "`nofree` and `nosync` claimed",
            (true, false) => "`nofree` claimed, `nosync` withheld: a callee may synchronise",
            (false, true) => "`nosync` claimed, `nofree` withheld: a callee may free",
            (false, false) => "`nofree` and `nosync` withheld: a callee may free and synchronise",
        }
    }
}

impl Proof {
    fn words(self) -> &'static str {
        match self {
            Proof::TouchesNoMemory => "`memory(none)`: the body reads and writes no memory",
            Proof::ReadsThroughParameters => {
                "`memory(argmem: read)`: the body writes nothing and reads only through its pointer parameters, and takes at least one parameter through a pointer"
            }
            Proof::ReadsOtherMemory => {
                "`memory(read)`: the body writes nothing, but reads memory its parameters do not reach"
            }
        }
    }
}

impl Taint {
    /// The node the refusal points at, when the premise sits in one expression.
    fn node(self) -> Option<HirNodeId> {
        match self {
            Taint::Expression { node, .. } => Some(node),
            Taint::Loop
            | Taint::Unwind
            | Taint::Release
            | Taint::Synchronize
            | Taint::OpaqueStatement
            | Taint::WritesElements
            | Taint::Pattern => None,
        }
    }

    fn blocker(self) -> (Blocker, String) {
        match self {
            Taint::Loop => (
                Blocker::BodyHoldsLoop,
                "the body holds a loop, `break` or `continue`, and a loop may never end".to_string(),
            ),
            Taint::Unwind => (
                Blocker::BodyMayUnwind,
                "the body holds a `throw`, `try` or `defer`".to_string(),
            ),
            Taint::Release => (
                Blocker::BodyReleasesStorage,
                "the body holds a statement that frees or tears down storage".to_string(),
            ),
            Taint::Synchronize => (
                Blocker::BodySynchronizes,
                "the body holds a `synchronized` region".to_string(),
            ),
            Taint::OpaqueStatement => (
                Blocker::BodyHoldsOpaqueStatement,
                "the body holds a nested block, nested item or base-constructor call, which the walk cannot tell from a region that owns scope state".to_string(),
            ),
            Taint::WritesElements => (
                Blocker::BodyWritesMemory,
                "the body fills, copies or moves array elements".to_string(),
            ),
            Taint::Pattern => (
                Blocker::PatternReadsMemory,
                "a `match` pattern compares a string or a constant, or projects out of the scrutinee".to_string(),
            ),
            Taint::Expression { shape, .. } => shape.blocker(),
        }
    }
}

impl ExpressionShape {
    fn blocker(self) -> (Blocker, String) {
        match self {
            ExpressionShape::Write => (
                Blocker::BodyWritesMemory,
                "an expression assigns, increments or decrements a place".to_string(),
            ),
            ExpressionShape::Call {
                callee: Some(callee),
            } => (
                Blocker::CalleeHasNoSummary,
                format!(
                    "the call to fn#{} has no usable summary: the callee is not classified yet, writes memory or may free",
                    callee.0
                ),
            ),
            ExpressionShape::Call { callee: None } => (
                Blocker::CalleeHasNoSummary,
                "the call is not a direct call to a function: a method, trait, builtin, constructor, vector operation, function value or import has no summary".to_string(),
            ),
            ExpressionShape::Other => (
                Blocker::ExpressionNotEffectFree,
                "an expression is neither an arithmetic leaf, a read through a place, nor a call to a summarised function".to_string(),
            ),
        }
    }
}

/// What the libm whitelist answers for one native declaration.
pub(super) struct NativeClaim<'a> {
    function: FunctionId,
    symbol: &'a str,
    /// The summary the whitelist vouches for, `None` for a symbol it does not.
    pub(super) info: Option<PurityInfo>,
}

impl<'a> NativeClaim<'a> {
    /// The whitelist's answer for `native`.
    pub(super) fn of(native: &'a HirFunction) -> Self {
        NativeClaim {
            function: native.id,
            symbol: native.linked_symbol(),
            info: native_purity(native),
        }
    }

    /// File the answer under the declaration.
    pub(super) fn file(&self) {
        record(|| {
            let (outcome, detail) = match self.info {
                Some(_) => (
                    Outcome::Applied(Reason::NativeLibmHasNoMemoryEffect),
                    format!(
                        "`memory(none)`: `{}` is a libm operation whose only effect is one the language cannot observe",
                        self.symbol
                    ),
                ),
                None => (
                    Outcome::Declined(Blocker::NativeNotWhitelisted),
                    format!(
                        "`{}` is a foreign declaration with no body to classify, and not a libm symbol the whitelist vouches for",
                        self.symbol
                    ),
                ),
            };
            Decision {
                pass: PASS_NAME,
                function: Some(self.function),
                node: None,
                subject: Subject::MemoryEffect,
                outcome,
                detail,
            }
        });
    }
}

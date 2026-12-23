//! The `noalias` verdict of one parameter, decided once and read twice: the
//! stamp takes its [`NoaliasGrant`], the decision journal files its reason.
//!
//! The verdict is computed whether or not anything records, so the stamp
//! cannot depend on the journal being on.

use axle_hir_core::ids::FunctionId;
use axle_hir_core::stamp::Reason;
use axle_hir_core::verdict::ParamPassing;

use axle_hir::program::HirParameter;

use axle_sema_decisions::{record, recording, Blocker, Decision, Outcome, Subject};

use super::{param_carries_pointer, param_is_unique_owner, AbiTypeIds, PASS};

/// Whether the parameter carries the LLVM `noalias` attribute.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::hir_analyses) enum NoaliasGrant {
    Granted,
    Withheld,
}

impl NoaliasGrant {
    pub(in crate::hir_analyses) fn is_granted(self) -> bool {
        matches!(self, NoaliasGrant::Granted)
    }
}

/// Why a parameter does or does not earn `noalias`, in the order the premises
/// are *needed*, so the answer names the first thing that would have to change.
///
/// The read-only copy comes first because it is the one shape that needs none
/// of them; then ownership before neighbourhood — a borrowed pointer would not
/// be announced even as its function's only one, and telling its author to
/// remove a sibling would not help.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum NoaliasVerdict {
    /// Not an `own` pointer, so the caller may still reach what it points at.
    AliasablePointee,
    /// Declared `@noalias` at the source.
    Annotated,
    /// The function's only pointer, and a unique owner of what it reaches.
    LoneUniqueOwner,
    /// A struct passed by read-only address: the caller's copy for this call.
    ReadOnlyCopy,
    /// An owning pointer, but other pointer parameters could name its memory.
    SiblingPointers { pointer_params: usize },
}

impl NoaliasVerdict {
    /// `p` is read before the stamp, when its `noalias` is the source's;
    /// `pointer_params` counts the function's pointer-carrying parameters, this
    /// one included.
    pub(super) fn of(p: &HirParameter, pointer_params: usize) -> Self {
        let private_copy = p.passing == ParamPassing::ByReadOnlyAddress;
        let unique_owner = param_is_unique_owner(&p.ty, p.ownership);

        match (
            private_copy,
            p.abi_attrs.noalias,
            unique_owner,
            pointer_params,
        ) {
            (true, _, _, _) => NoaliasVerdict::ReadOnlyCopy,
            (false, true, _, _) => NoaliasVerdict::Annotated,
            (false, false, false, _) => NoaliasVerdict::AliasablePointee,
            (false, false, true, 1) => NoaliasVerdict::LoneUniqueOwner,
            (false, false, true, _) => NoaliasVerdict::SiblingPointers { pointer_params },
        }
    }

    pub(super) fn grant(self) -> NoaliasGrant {
        match self {
            NoaliasVerdict::Annotated
            | NoaliasVerdict::LoneUniqueOwner
            | NoaliasVerdict::ReadOnlyCopy => NoaliasGrant::Granted,
            NoaliasVerdict::AliasablePointee | NoaliasVerdict::SiblingPointers { .. } => {
                NoaliasGrant::Withheld
            }
        }
    }

    /// The journal's outcome and wording for this verdict.
    fn outcome_and_detail(self) -> (Outcome, String) {
        match self {
            NoaliasVerdict::ReadOnlyCopy => (
                Outcome::Applied(Reason::ReadOnlyAddressIsTheCallersCopy),
                "read-only address is the caller's copy".to_string(),
            ),
            NoaliasVerdict::Annotated => (
                Outcome::Applied(Reason::LonePointerUniqueOwner),
                "declared `@noalias` at the source".to_string(),
            ),
            NoaliasVerdict::AliasablePointee => (
                Outcome::Declined(Blocker::AliasablePointee),
                "not an `own` pointer, so the caller may still reach what it points at"
                    .to_string(),
            ),
            NoaliasVerdict::SiblingPointers { pointer_params } => (
                Outcome::Declined(Blocker::SiblingPointerParameter),
                format!(
                    "owns what it reaches, but {pointer_params} pointer parameters could name the same memory"
                ),
            ),
            NoaliasVerdict::LoneUniqueOwner => (
                Outcome::Applied(Reason::LonePointerUniqueOwner),
                "the function's only pointer, and a unique owner of what it reaches".to_string(),
            ),
        }
    }

    /// File the verdict for the journal.
    ///
    /// Only **pointer** parameters are filed, plus a parameter passed by
    /// read-only address: a by-value scalar has no pointee for the attribute to
    /// be about, so posing the question of it would bury the answer for the
    /// parameters that did ask.
    pub(super) fn file(self, fname: &str, fid: FunctionId, p: &HirParameter, ids: &AbiTypeIds) {
        let private_copy = p.passing == ParamPassing::ByReadOnlyAddress;
        if !recording() || !(private_copy || param_carries_pointer(&p.ty, ids)) {
            return;
        }

        let (outcome, detail) = self.outcome_and_detail();
        let (fname, pname) = (fname.to_string(), p.name.clone());
        record(move || Decision {
            pass: PASS,
            function: Some(fid),
            node: None,
            subject: Subject::ParameterAbi,
            outcome,
            detail: format!("`{fname}` parameter `{pname}`: {detail}"),
        });
    }
}

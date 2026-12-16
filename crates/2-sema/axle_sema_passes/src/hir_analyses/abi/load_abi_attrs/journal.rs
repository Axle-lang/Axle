//! The decision journal's record of each pointer load `load_abi_attrs` weighs.
//!
//! Entry: a [`LoadVerdict`] for a field access, or a [`BindingVerdict`] for a
//! local. Exit: one line per load that materialises a pointer wrapper (or a
//! nullable one): the assumption it earned, or the premise it lacked. A load of
//! anything else is not a candidate and files nothing, since every scalar field
//! of the program would otherwise report that it is not a pointer.

use axle_hir_core::stamp::Reason;

use axle_sema_decisions::{record, Blocker, Decision, Outcome, Subject};

use super::verdict::{BindingSite, BindingVerdict, Dereferenceable, LoadSite, LoadVerdict};

const PASS: &str = "load_abi_attrs";

impl LoadVerdict {
    /// File this verdict for the access at `site`.
    pub(super) fn file(self, site: LoadSite) {
        record(move || {
            let (outcome, detail) = match self {
                LoadVerdict::NonNull(dereferenceable) => (
                    Outcome::Applied(Reason::OwnedPointerLoadIsNonNull),
                    dereferenceable.words().to_string(),
                ),
                LoadVerdict::MayBeNull => (
                    Outcome::Declined(Blocker::LoadedPointerMayBeNull),
                    "the loaded slot is declared nullable, so `!nonnull` would let the optimiser delete the test that reads its null"
                        .to_string(),
                ),
                LoadVerdict::ReadsRawSlot => (
                    Outcome::Declined(Blocker::LoadReadsTheRawSlot),
                    "the load is the read a teardown or refcount operation makes of the slot as it is, zero included"
                        .to_string(),
                ),
            };
            Decision {
                pass: PASS,
                function: site.function,
                node: Some(site.node),
                subject: Subject::LoadAssumption,
                outcome,
                detail,
            }
        });
    }
}

impl Dereferenceable {
    fn words(self) -> &'static str {
        match self {
            Dereferenceable::Class(_) => {
                "an owning or borrowing pointer wrapper, so `!nonnull` holds, and `!dereferenceable` over its class"
            }
            Dereferenceable::WeakPayload => {
                "a pointer wrapper, so `!nonnull` holds, but a weak handle's payload may already be freed, so nothing is dereferenceable"
            }
            Dereferenceable::NoClassLayout => {
                "a pointer wrapper, so `!nonnull` holds, but the pointee is no class with a resolvable layout, so nothing is dereferenceable"
            }
        }
    }
}

impl BindingVerdict {
    /// File this verdict for the binding at `site`.
    pub(super) fn file(self, site: BindingSite<'_>) {
        record(|| {
            let (outcome, words) = match self {
                BindingVerdict::ProvenNonNull => (
                    Outcome::Applied(Reason::BindingProvenNonNull),
                    "a pointer wrapper whose nullability is proven non-null",
                ),
                BindingVerdict::NullabilityNotProven => (
                    Outcome::Declined(Blocker::BindingNullabilityNotProven),
                    "a pointer wrapper no call site or assignment proves non-null, so a zeroed slot's null may reach a load of it",
                ),
            };
            Decision {
                pass: PASS,
                function: Some(site.function),
                node: None,
                subject: Subject::LoadAssumption,
                outcome,
                detail: format!("`{}` local `{}`: {}", site.function_name, site.local, words),
            }
        });
    }
}

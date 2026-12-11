//! The journal lines `refcount_balance` files about the alias bindings it kept or
//! unpaired.
//!
//! The verdict is `axle_sema_facts::ownership::rc::alias_pair_verdicts`, which
//! returns the reason beside the answer; the stamp
//! (`HirLocal::refcount_pair_is_net_zero`) and these lines are written from the
//! same value, so they are one derivation. Only alias candidates — a binding
//! initialised from a bare, earlier-declared `Shared<T>` local — are filed: any
//! other binding was never a question the pass asked.
//!
//! Entry: the verdicts of one function. Exit: one decision per candidate, at its
//! function, and nothing when no recorder is live.

use std::collections::HashMap;

use axle_hir_core::ids::LocalId;
use axle_hir_core::stamp::Reason;

use axle_hir::program::HirFunction;

use axle_sema_decisions::{record, Blocker, Decision, Outcome, Subject};
use axle_sema_facts::ownership::rc::{AliasPair, AliasPairKept};

/// The function whose alias bindings are being filed.
pub(super) struct AliasPairJournal<'a> {
    pub(super) function: &'a HirFunction,
}

impl AliasPairJournal<'_> {
    /// File one verdict per alias candidate: the pair dropped, or the premise
    /// that kept it.
    pub(super) fn file(&self, verdicts: &HashMap<LocalId, AliasPair>) {
        for local in &self.function.locals {
            let Some(pair) = verdicts.get(&local.id) else {
                continue;
            };
            record(|| {
                let (outcome, detail) = match pair {
                    AliasPair::NetZero => (
                        Outcome::Applied(Reason::AliasHeldBySource),
                        format!(
                            "`{}` is read once, as a projection receiver, while its source keeps its count",
                            local.name
                        ),
                    ),
                    AliasPair::Kept(kept) => Self::refusal(&local.name, *kept),
                };
                Decision {
                    pass: "refcount_balance",
                    function: Some(self.function.id),
                    node: None,
                    subject: Subject::AliasRefcountPair,
                    outcome,
                    detail,
                }
            });
        }
    }

    /// The blocker and the wording for an alias that keeps its pair.
    fn refusal(alias: &str, kept: AliasPairKept) -> (Outcome, String) {
        match kept {
            AliasPairKept::Repointed => (
                Outcome::Declined(Blocker::AliasRepointed),
                format!("`{alias}` is assigned after its declaration"),
            ),
            AliasPairKept::SourceRepointed => (
                Outcome::Declined(Blocker::AliasSourceRepointed),
                format!("the binding `{alias}` was read from is assigned"),
            ),
            AliasPairKept::ReadMoreThanOnce { reads } => (
                Outcome::Declined(Blocker::AliasReadMoreThanOnce),
                format!("`{alias}` is read {reads} times, and only a single read is admitted"),
            ),
            AliasPairKept::NotReadAsProjectionReceiver => (
                Outcome::Declined(Blocker::AliasNotReadAsProjectionReceiver),
                format!(
                    "`{alias}` is never read, or its one read is not the receiver of a projection"
                ),
            ),
            AliasPairKept::SourceReadByConsumer => (
                Outcome::Declined(Blocker::AliasSourceReadByConsumer),
                format!(
                    "the binding `{alias}` was read from is passed on, returned or transitioned while `{alias}` is alive"
                ),
            ),
        }
    }
}

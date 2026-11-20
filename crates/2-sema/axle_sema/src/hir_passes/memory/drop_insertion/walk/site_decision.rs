//! The walker's door to the site decisions: state what the producers proved
//! about the allocation a binding is initialised with, file the verdict, and
//! read back which exits release it.
//!
//! Entry: the declaration of the binding, before anything is registered for it.
//! Exit: the site has one filed decision; a second filing of the same site is an
//! internal error carrying the allocation's span.

use std::collections::HashMap;
use std::mem;

use axle_diagnostics::Span;
use axle_hir::{
    AllocEscape, HirExpr, HirExprKind, HirFunction, HirNodeId, HirVariableDecl, LocalId,
};
use axle_sema_kernel::ownership::decide::{decide, Filed, LeakReason};

use super::walker::Walker;
use crate::error::SemanticError;
use crate::hir_passes::memory::drop_insertion::bindings::drop_flags::FlagIntent;
use crate::hir_passes::memory::drop_insertion::decision::facts::{
    counted_site, displaced_handed_on_site, displaced_leaked_site, frame_site,
};
use crate::hir_passes::memory::drop_insertion::decision::heap_site::{Handover, HeapSite};
use crate::hir_passes::memory::drop_insertion::decision::sites::{AllocationSites, SiteTier};
use crate::hir_passes::memory::drop_insertion::decision::store_sites::StoreSites;
use crate::hir_passes::memory::drop_insertion::decision::SiteFacts;
use crate::hir_passes::memory::drop_insertion::ledger::release::Backed;
use crate::hir_passes::memory::drop_insertion::ledger::release_audit;
use crate::hir_passes::memory::drop_insertion::ledger::scope::ExitPaths;

/// The store a displaced value is the verdict of.
#[derive(Clone, Copy)]
pub(in super::super) struct DisplacedStore {
    /// The assignment node.
    pub(in super::super) node: HirNodeId,
    /// Where it is written, for a diagnostic.
    pub(in super::super) span: Span,
}

impl DisplacedStore {
    /// The store `assign` is.
    pub(in super::super) fn of(assign: &HirExpr) -> Self {
        DisplacedStore {
            node: assign.id,
            span: assign.span,
        }
    }
}

/// The pass a broken-invariant diagnostic names.
pub(in super::super) const PASS_NAME: &str = "drop_insertion";

impl Walker<'_> {
    /// What the producers proved about the heap allocation `site` that
    /// initialises `binding`.
    pub(in super::super) fn heap_site(
        &self,
        site: HirNodeId,
        escape: AllocEscape,
        binding: LocalId,
        flag: FlagIntent,
    ) -> HeapSite {
        HeapSite {
            site,
            escape,
            handover: self.handover_of(binding, flag),
            departures: self.departures.of_binding(binding),
        }
    }

    /// File the decision of the heap allocation a binding is initialised with,
    /// whichever way the declaration then releases it: an object from the
    /// escape verdict stamped on it, an array buffer from whether the body
    /// moves its binding out (a buffer carries no escape stamp). The tiers that
    /// reclaim their own storage are decided at the end of the walk.
    pub(in super::super) fn file_bound_heap_site(
        &mut self,
        decl: &HirVariableDecl,
        flag: FlagIntent,
    ) {
        let Some(init) = decl.init.as_ref().map(HirExpr::peel_casts) else {
            return;
        };
        let escape = match SiteTier::of(init) {
            Some(SiteTier::HeapObject { escape }) => escape,
            Some(SiteTier::HeapBuffer) => match self.moved_out.contains(&decl.local) {
                true => AllocEscape::Escapes,
                false => AllocEscape::Confined,
            },
            Some(SiteTier::Frame | SiteTier::Arena | SiteTier::Counted) | None => return,
        };
        let site = self.heap_site(init.id, escape, decl.local, flag);
        self.file_site_decision(init.id, &site.facts(), init.span);
    }

    /// File the decision `facts` earn for `site`.
    pub(in super::super) fn file_site_decision(
        &mut self,
        site: HirNodeId,
        facts: &SiteFacts,
        span: Span,
    ) {
        let filed = self.decisions.file(site, decide(facts));
        match filed {
            Filed::Accepted => {}
            Filed::Held => self.errors.push(SemanticError::lowering_invariant_broken(
                PASS_NAME,
                "this allocation site was decided twice",
                span,
            )),
        }
    }

    /// File what the store `store` does with the value it displaces: the one
    /// verdict of that store, whichever reclaim concluded it.
    pub(in super::super) fn file_displaced_store(
        &mut self,
        store: DisplacedStore,
        facts: &SiteFacts,
    ) {
        self.file_site_decision(store.node, facts, store.span);
    }

    /// File the verdict of a store into `target` that releases nothing of the
    /// value it displaces, read before the name moves: another name holding
    /// that value's release settles it, and otherwise the store leaves it.
    pub(in super::super) fn file_displaced_left_by(&mut self, store: &HirExpr, target: LocalId) {
        let name = Backed::Local(target);
        let facts = match self.releases.holder(&name) {
            Some(holder) if *holder != name => displaced_handed_on_site(),
            Some(_) | None => displaced_leaked_site(LeakReason::DisplacedOwnerUnproven),
        };
        self.file_displaced_store(DisplacedStore::of(store), &facts);
    }

    /// File `facts` for the allocation `value` stores, when it is a heap
    /// allocation: the store that settles where it goes is its decision.
    pub(in super::super) fn file_stored_allocation(&mut self, value: &HirExpr, facts: &SiteFacts) {
        let allocation = value.peel_casts();
        match SiteTier::of(allocation) {
            Some(SiteTier::HeapObject { .. } | SiteTier::HeapBuffer) => {
                self.file_site_decision(allocation.id, facts, allocation.span);
            }
            Some(SiteTier::Frame | SiteTier::Arena | SiteTier::Counted) | None => {}
        }
    }

    /// File the decision of a value the frame owns: a stack object, or what a
    /// branch of confined objects yields. `init` is the declaration's
    /// initialiser, seen through the widening casts that name the same storage.
    pub(in super::super) fn file_frame_site(&mut self, init: Option<&HirExpr>, span: Span) {
        let Some(init) = init else {
            return;
        };
        self.file_site_decision(init.peel_casts().id, &frame_site(), span);
    }

    /// File the decision of a counted object: a `share new` initialiser is
    /// released by the last drop of its count.
    pub(in super::super) fn file_counted_site(&mut self, init: Option<&HirExpr>, span: Span) {
        let Some(init) = init else {
            return;
        };
        let init = init.peel_casts();
        if matches!(init.kind, HirExprKind::SharedAlloc(_)) {
            self.file_site_decision(init.id, &counted_site(), span);
        }
    }

    /// End of the walk: file what the tier or the position of each site fixes,
    /// report the table when the audit is on, then close it against every
    /// allocation of the body and every store onto an owning target. A site or a
    /// store with no verdict, and a refused verdict, are internal errors at the
    /// allocation or the store: a store no reclaim examined would otherwise drop
    /// the value it displaces without a word.
    pub(in super::super) fn close_site_decisions(
        &mut self,
        f: &HirFunction,
        sites: &AllocationSites,
        stores: &StoreSites,
    ) {
        for site in sites.iter() {
            if self.decisions.get(site.id).is_some() {
                continue;
            }
            if let Some(facts) = site.residual(&self.departures.in_place(site.id)) {
                self.file_site_decision(site.id, &facts, site.span);
            }
        }
        let store_spans: HashMap<HirNodeId, Span> = stores
            .iter()
            .map(|store| (store.node, store.span))
            .collect();
        let spans = sites.spans();
        let every_span: HashMap<HirNodeId, Span> = spans
            .iter()
            .chain(&store_spans)
            .map(|(id, span)| (*id, *span))
            .collect();
        release_audit::report_decisions(f, &self.decisions, &every_span);
        let closed = mem::take(&mut self.decisions)
            .close(sites.ids().into_iter().chain(store_spans.keys().copied()));
        for id in closed.missing {
            if let Some(span) = spans.get(&id) {
                self.errors
                    .push(SemanticError::allocation_without_release_verdict(*span));
            } else if let Some(span) = store_spans.get(&id) {
                self.errors
                    .push(SemanticError::store_without_release_verdict(*span));
            }
        }
        for (id, reason) in closed.refused {
            let span = spans.get(&id).or_else(|| store_spans.get(&id));
            if let Some(span) = span {
                self.errors.push(SemanticError::allocation_release_refused(
                    reason.describe(),
                    *span,
                ));
            }
        }
    }

    /// The exits that release the value the site `site` allocates, per the
    /// decision filed for it.
    pub(in super::super) fn exits_owed_at(&self, site: HirNodeId) -> Option<ExitPaths> {
        self.decisions.exits_owed(site)
    }

    /// On which paths `binding`'s value leaves, as the producers proved it: a
    /// flag minted for it means some paths only, a departure watch means at a
    /// statement of its block, and neither means every path.
    fn handover_of(&self, binding: LocalId, flag: FlagIntent) -> Handover {
        match flag {
            FlagIntent::Mint(owner) => Handover::Conditional { flag: owner },
            FlagIntent::NoFlag | FlagIntent::Withhold(_) | FlagIntent::Join(_) => {
                match self.departing.contains(binding) {
                    true => Handover::LaterInBlock,
                    false => Handover::Always,
                }
            }
        }
    }
}

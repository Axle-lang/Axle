//! What a caller's solved state proves about the actuals of one call, restated in
//! the callee's own terms.
//!
//! Entry: a call site and the state entering it. Exit: a store over the callee's
//! canonical interface keys, which any reader interprets without the caller.

use std::collections::HashMap;

use axle_common::limits;
use axle_hir_core::ids::{HirNodeId, ParamId};

use axle_sema_kernel::relational::{row_bound, tighten, Dbc, DiffKey, Graph, SENTINEL_KEY};

use crate::hir_analyses::relational::domain::terms;
use crate::hir_analyses::relational::graph::cfg_types::CallSiteRec;
use crate::hir_analyses::relational::interproc::interface;
use crate::hir_analyses::relational::trace;

/// Per call node, what the caller's converged state proves about the actuals,
/// keyed by the callee's **canonical interface positions**
/// ([`interface::canonical_key`]) so the store outlives the caller's own
/// [`terms::KeyMap`] and any reader can interpret it from the parameter count
/// alone. Carries every difference relation among those terms — an index bound,
/// an offset bound, a size bound — never a fact about one of them in particular.
pub(crate) type InterfaceFacts = HashMap<HirNodeId, Dbc>;

/// One interface term of a call site, named by the key the caller's state
/// holds it under and by the callee's canonical key.
#[derive(Clone, Copy)]
struct InterfaceTerm {
    caller_key: u32,
    callee_key: u32,
}

impl InterfaceTerm {
    /// `term` of the callee's interface, held by the caller under `caller_key`;
    /// `None` when either side has no key for it.
    fn named(caller_key: Option<u32>, term: terms::Term) -> Option<Self> {
        Some(InterfaceTerm {
            caller_key: caller_key?,
            callee_key: interface::canonical_key(term)?,
        })
    }

    /// Every interface term `site` can name: κ0, which maps to itself, then the
    /// value and the logical size of each actual.
    fn all_of(site: &CallSiteRec) -> Vec<Self> {
        let mut terms = vec![InterfaceTerm {
            caller_key: SENTINEL_KEY,
            callee_key: SENTINEL_KEY,
        }];
        for (position, arg) in (0..).map(ParamId::new).zip(&site.args) {
            let value = terms::Term::Param(position);
            let size = terms::Term::ContainerSize(terms::Place::Param(position));
            terms.extend(Self::named(arg.own, value));
            terms.extend(Self::named(arg.container_size, size));
        }
        terms
    }
}

impl CallSiteRec {
    /// The caller's proven relations among this call's actuals, stated over the
    /// callee's canonical interface keys. `caller` names the function in the trace.
    ///
    /// Every ordered pair of the terms the site can name is asked of the caller's
    /// state and a finite bound is recorded, so the store carries whatever holds —
    /// `i < recv.size()`, `off ≤ n`, `lo ≤ hi` — rather than one distinguished
    /// relation. κ0 is one of the terms, so non-negativity crosses the boundary
    /// like anything else.
    pub(super) fn interface_facts(&self, caller: &str, state: &Dbc) -> Dbc {
        let terms = InterfaceTerm::all_of(self);
        let mut facts = Dbc::new();

        // One relaxation per source, over one layout of the state: a row holds
        // every `hi − lo` a query per pair would ask for.
        let graph = Graph::of(state);
        for lo in &terms {
            let (row, _) = graph.relax(lo.caller_key, limits::REL_MAX_HOPS);
            for hi in terms.iter().filter(|hi| hi.callee_key != lo.callee_key) {
                // A term is itself: a cycle through the source can tighten the
                // row's own entry, which is no bound between two actuals.
                let bound = match hi.caller_key == lo.caller_key {
                    true => 0,
                    false => row_bound(&row, hi.caller_key),
                };
                if bound < axle_interval::POS_INF {
                    trace::interface_edge(
                        caller,
                        self.hir_node,
                        hi.callee_key,
                        lo.callee_key,
                        bound,
                    );
                    tighten(
                        &mut facts,
                        DiffKey::new(hi.callee_key, lo.callee_key),
                        bound,
                    );
                }
            }
        }
        facts
    }
}

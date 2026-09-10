//! Read-only views of a built constraint-CFG.
//!
//! The builder in [`super`] assembles the graph; these are the accessors
//! the flow solver and the stamp pass read it back through. Separated so the
//! build walk — where the control-flow modelling and its soundness argument
//! live — is not read alongside plain field projections.

use std::collections::HashMap;

use axle_sema_kernel::dataflow::propagate;

use super::Cfg;
use crate::hir_analyses::relational::cfg_types::Payload;
use crate::hir_analyses::relational::record::Rec;

impl Cfg<'_> {
    /// The exit nodes (returns / throws + fallthrough tail).
    pub(in crate::hir_analyses::relational) fn exits(&self) -> &[usize] {
        match &self.built {
            Some(b) => b.exits(),
            None => &[],
        }
    }

    /// The resolved call sites recorded during the build (empty without a
    /// [`SizeCtx`]) — the interprocedural entry-fact query sites.
    pub(in crate::hir_analyses::relational) fn call_sites(
        &self,
    ) -> &[crate::hir_analyses::relational::cfg_types::CallSiteRec] {
        &self.call_sites
    }

    /// `(container_size_key, ceiling)` for every container whose `.size()`
    /// accessor's return width caps it — the type-level upper bound the flow
    /// re-injects at every node beside the `cs ≥ 0` floor.
    pub(in crate::hir_analyses::relational) fn cs_caps(
        &self,
    ) -> &std::collections::HashMap<u32, i128> {
        &self.cs_caps
    }

    pub(in crate::hir_analyses::relational) fn bailed(&self) -> bool {
        self.bailed
    }

    /// The predecessor lists. Every id in them is in range: the builder minted
    /// all of them, so there was never a number for the walk to get wrong.
    pub(in crate::hir_analyses::relational) fn preds(&self) -> &[Vec<usize>] {
        match &self.built {
            Some(b) => b.preds(),
            None => &[],
        }
    }

    /// The per-node payloads, index-aligned with [`Self::preds`].
    pub(in crate::hir_analyses::relational) fn payloads(&self) -> &[Payload] {
        match &self.built {
            Some(b) => b.nodes(),
            None => &[],
        }
    }

    /// The bare-binding keys that face a length / size bound — the index /
    /// counter side of an `idx < len` relation — closed under the counter
    /// arithmetic that carries such a bound. Seeded from every binding that
    /// appears opposite a [`crate::hir_analyses::relational::terms::KeyMap::bound_keys`]
    /// term in a guard (`idx − len ≤ c`) or is the target / base of a quotient
    /// (`parent = (i-1)/2`) or a self-shift, then propagated across binding↔binding
    /// equalities (a rebind `i = parent`, a `let i = size`). The loop-header merge
    /// pins each `idx − bound` relation over *this* set (plus the bound + κ0 keys)
    /// so a transitive `parent < len` survives the sparse join — restricted to the
    /// counter-carried bindings, not an all-locals close-over (the perf trap a
    /// whole-binding subgraph is on a function with many locals).
    pub(in crate::hir_analyses::relational) fn index_keys(&self) -> Vec<u32> {
        use std::collections::HashSet;
        let bound: HashSet<u32> = self.keys.bound_keys().into_iter().collect();
        if bound.is_empty() {
            return Vec::new();
        }
        let bindings: HashSet<u32> = self.keys.binding_keys().into_iter().collect();
        let mut out: HashSet<u32> = HashSet::new();
        // Seed: bindings guarded against a bound term, and every counter that
        // produces / feeds a quotient or a self-shift.
        for p in self.payloads() {
            for &(dk, _) in &p.assume {
                if bound.contains(&dk.lo) && bindings.contains(&dk.hi) {
                    out.insert(dk.hi);
                }
                if bound.contains(&dk.hi) && bindings.contains(&dk.lo) {
                    out.insert(dk.lo);
                }
            }
            for &(target, base, _) in &p.quotients {
                out.insert(target);
                out.insert(base);
            }
            // A product's two ends carry each other's bound exactly as a
            // quotient's do — the sift-child index and its counter.
            for &(target, base, _, _) in &p.products {
                out.insert(target);
                out.insert(base);
            }
            for &(k, _) in &p.shifts {
                if bindings.contains(&k) {
                    out.insert(k);
                }
            }
        }
        // Propagate across binding↔binding equalities (a `let i = size` seed, a
        // rebind `i = parent`): if one side carries a bound, so does the other.
        // The equalities are symmetric, so each one is two edges.
        let mut edges: HashMap<u32, Vec<u32>> = HashMap::new();
        for p in self.payloads() {
            for &(dk, _) in &p.assume {
                if bindings.contains(&dk.hi) && bindings.contains(&dk.lo) {
                    edges.entry(dk.hi).or_default().push(dk.lo);
                    edges.entry(dk.lo).or_default().push(dk.hi);
                }
            }
        }
        // The kernel's reachability engine runs the closure. It carries no
        // budget — each key is enqueued once — so the result is never a
        // truncated ascent the caller would have to distrust.
        //
        // A key absent from `edges` stands in no binding↔binding equality, so
        // the empty list is the answer and not a default. Were it ever a
        // default, it would err by **dropping** a key from the pin set: the
        // loop-header merge would then lose a transitive `parent < len`, and
        // the access keeps its bounds check. Lost elision, never lost guard.
        propagate(out, |k| edges.get(&k).cloned().unwrap_or_default())
            .into_iter()
            .collect()
    }

    pub(in crate::hir_analyses::relational) fn accesses(&self) -> &[Rec] {
        &self.accesses
    }
}

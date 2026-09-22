//! The closure over `axle_hir`'s call graph, from the signatures that ask the
//! node.
//!
//! Entry: the declarations. Exit: which of them a derivation reaches, and which
//! of those codegen could spell.

use std::collections::{BTreeMap, BTreeSet};

use crate::passes::hir_fact_call_in_codegen::declarations::Declaration;

/// What the closure reached, and which of it codegen could spell.
pub(crate) struct Reach {
    /// The names codegen may not call: reached *and* public.
    pub(crate) forbidden: BTreeSet<String>,
    /// Every name the closure reached, private ones included - what a held
    /// value cannot be allowed to carry out of the graph.
    pub(crate) reached: BTreeSet<String>,
}

/// Reachability is a property of a *declaration*, and the ban is a list of
/// *names*, so the two are kept apart: a helper joins because its own body
/// reaches, never because it shares a name with one that does. Otherwise a
/// `classify(&HirType, …)` in another file would answer for a `classify(&self,
/// &HirExpr)` it has nothing to do with.
///
/// The walk is indexed by callee, so each declaration is added to the frontier
/// once: the alternative - rescanning every declaration per name - is quadratic
/// in a crate whose size is nobody's business but its own.
///
/// The closure over-approximates in one direction only, deliberately. A call
/// whose name merely *collides* with a reached helper's lets the calling
/// declaration join, and a joined name is reported only where codegen spells it
/// at a call - so the error a collision can make is a finding to read, never a
/// reach the rule loses.
pub(crate) fn reach(declarations: &[Declaration]) -> Reach {
    let mut callers: BTreeMap<&str, Vec<usize>> = BTreeMap::new();
    for (i, d) in declarations.iter().enumerate() {
        for called in &d.called {
            callers.entry(called.as_str()).or_default().push(i);
        }
    }

    let mut is_reached: Vec<bool> = vec![false; declarations.len()];
    let mut reached: BTreeSet<String> = BTreeSet::new();
    let mut frontier: Vec<usize> = Vec::new();
    for (i, d) in declarations.iter().enumerate() {
        if d.asks_the_node {
            is_reached[i] = true;
            reached.insert(d.name.clone());
            frontier.push(i);
        }
    }

    while let Some(i) = frontier.pop() {
        for &j in callers
            .get(declarations[i].name.as_str())
            .into_iter()
            .flatten()
        {
            if !is_reached[j] {
                is_reached[j] = true;
                reached.insert(declarations[j].name.clone());
                frontier.push(j);
            }
        }
    }

    let forbidden = declarations
        .iter()
        .zip(&is_reached)
        .filter(|(d, reached)| **reached && d.reachable)
        .map(|(d, _)| d.name.clone())
        .collect();

    Reach { forbidden, reached }
}

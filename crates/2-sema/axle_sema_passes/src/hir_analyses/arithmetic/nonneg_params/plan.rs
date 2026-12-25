//! What the seeding tours read about the program that no tour changes, and the
//! question they ask of it: which parameters the call sites prove.
//!
//! Entry: a program before the first tour. Exit: a [`SeedingPlan`] holding the
//! call sites and the named callees of every body, both read once. The query
//! evaluates that shape against the intervals proven so far.

use std::collections::HashMap;

use axle_hir_core::ids::{FunctionId, ParamId};
use axle_interval::Interval;

use axle_hir::program::HirProgram;

use super::call_sites::{ArgumentSource, CallSites};
use crate::hir_analyses::callee_lists::CalleeLists;
use crate::hir_analyses::enumerated_calls::EnumeratedCalls;

/// The seed interval of each integer parameter a function is proven to receive.
pub(super) type ParamSeeds = HashMap<FunctionId, HashMap<ParamId, Interval>>;

/// The call sites and the named callees of a program, read once.
pub(super) struct SeedingPlan {
    sites: CallSites,
    callees: CalleeLists,
}

impl SeedingPlan {
    /// Walk the program for its call sites and its named callees.
    pub(super) fn of(program: &HirProgram) -> Self {
        Self {
            sites: CallSites::of(program),
            callees: CalleeLists::of(program),
        }
    }

    /// The functions each body calls by name: the ones whose summaries it reads.
    pub(super) fn callees(&self) -> &CalleeLists {
        &self.callees
    }

    /// For each function whose callers are all enumerable, the seed interval of
    /// each integer parameter proven non-negative at **every** call site. A
    /// parameter with even one unproven site is absent; a function with no seeded
    /// parameter is absent.
    ///
    /// A method is seeded like a free function: what a seed needs is not the
    /// callee's shape but the guarantee that every caller is one the collector saw,
    /// and [`EnumeratedCalls`] answers exactly that — for a method it additionally
    /// rules out an override and a trait slot, which a `(class, method)` search
    /// cannot find. A function with no visible direct call site has nothing to
    /// prove a parameter from, and one reached only by an unmodelled edge must not
    /// be stamped.
    pub(super) fn param_seeds(
        &self,
        program: &HirProgram,
        enumerated: &EnumeratedCalls,
    ) -> ParamSeeds {
        let mut out = ParamSeeds::new();
        for f in &program.functions {
            if !enumerated.complete(f.id) {
                continue;
            }
            let Some(sites) = self.sites.entering(f.id).filter(|s| !s.is_empty()) else {
                continue;
            };
            let callers = CallerFacts::of(sites, program);
            let mut param_seeds = HashMap::new();
            for (index, param) in f.params.iter().enumerate() {
                if !param.ty.is_integer() {
                    continue;
                }
                if let Some(proven) = callers.joined(index) {
                    param_seeds.insert(param.id, proven);
                }
            }
            if !param_seeds.is_empty() {
                out.insert(f.id, param_seeds);
            }
        }
        out
    }
}

/// What every direct call into one function proves about its arguments.
struct CallerFacts {
    /// One row per call site: the proven non-negative interval of each argument.
    /// Never empty: a function nothing calls has no caller to prove anything.
    calls: Vec<Vec<Option<Interval>>>,
}

impl CallerFacts {
    fn of(sites: &[Vec<ArgumentSource>], program: &HirProgram) -> Self {
        Self {
            calls: sites
                .iter()
                .map(|site| {
                    site.iter()
                        .map(|argument| argument.nonneg_interval(program))
                        .collect()
                })
                .collect(),
        }
    }

    /// The join of argument `param`'s proven interval across every call, or `None`
    /// when any call leaves it unproven (absent argument, or an argument `range`
    /// did not prove non-negative). The join of non-negative intervals is
    /// non-negative, and carries a finite upper bound whenever every site does.
    fn joined(&self, param: usize) -> Option<Interval> {
        let proven: Option<Vec<Interval>> = self
            .calls
            .iter()
            .map(|call| call.get(param).copied().flatten())
            .collect();
        proven.map(Interval::join_all)
    }
}

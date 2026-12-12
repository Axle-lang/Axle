//! What the seeding tours read about the program that no tour changes, and the
//! two questions they ask of it: which parameters a call site proves, and which
//! bodies a tour must re-interpret.
//!
//! Entry: a program before the first tour. Exit: a [`SeedingPlan`] holding the
//! call sites and the named callees of every body, both read once. Every query
//! evaluates that shape against the intervals and summaries proven so far.

use std::collections::HashMap;

use axle_hir_core::ids::{FunctionId, ParamId};
use axle_interval::Interval;

use axle_hir::program::HirProgram;

use super::call_sites::{ArgumentSource, CallSites};
use crate::hir_analyses::callee_lists::CalleeLists;
use crate::hir_analyses::enumerated_calls::EnumeratedCalls;
use crate::hir_analyses::range::CalleeSummaries;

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

    /// The functions each body calls by name, which the summary table is keyed by.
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
            let param_seeds: HashMap<ParamId, Interval> = f
                .params
                .iter()
                .enumerate()
                .filter(|(_, p)| p.ty.is_integer())
                .filter_map(|(index, p)| Some((p.id, callers.joined(index)?)))
                .collect();
            if !param_seeds.is_empty() {
                out.insert(f.id, param_seeds);
            }
        }
        out
    }

    /// Which bodies this tour re-interprets: the ones with a parameter seed, plus
    /// the ones that **call** a summarised function.
    ///
    /// The second half is the point, not an optimisation. A summary is consumed at
    /// the call site, and the caller need not have a seed of its own — `main` never
    /// does (its callers are outside the program, so it is excluded from seeding),
    /// and `main` is where a driver loop threading `s = mix(s)` usually lives.
    /// Restricting the walk to seeded functions left exactly that case out.
    ///
    /// A body with neither is skipped: re-interpreting it would reproduce what the
    /// intraprocedural `range` pass already recorded. A function whose callees the
    /// plan does not know is re-interpreted, never skipped.
    pub(super) fn bodies_to_reinterpret(
        &self,
        program: &HirProgram,
        seeds: &ParamSeeds,
        known: &CalleeSummaries,
    ) -> Vec<FunctionId> {
        program
            .functions
            .iter()
            .filter(|f| {
                seeds.contains_key(&f.id)
                    || self.callees.callees_of(f.id).is_none_or(|named| {
                        named
                            .iter()
                            .any(|callee| known.summary_of_function(*callee).is_some())
                    })
            })
            .map(|f| f.id)
            .collect()
    }
}

/// What every direct call into one function proves about its arguments.
struct CallerFacts {
    /// One row per call site: the proven non-negative interval of each argument.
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
        let mut joined: Option<Interval> = None;
        for call in &self.calls {
            let proven = (*call.get(param)?)?;
            joined = Some(match joined {
                Some(so_far) => so_far.join(proven),
                None => proven,
            });
        }
        joined
    }
}

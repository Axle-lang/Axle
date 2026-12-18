//! The element count a function's array parameter has at entry, concluded from
//! what every caller passes.
//!
//! Entry: a final program whose bodies are complete. Exit: each free function
//! whose every call is listed ([`EnumeratedCalls`]) and whose callers all pass a
//! buffer of one known count for an array parameter carries that count in
//! `HirFunction::entry_buffer_counts`, which [`super::len_source`] reads like a
//! local's declared count.
//!
//! A caller's argument names a count only as a bare local the caller never
//! re-binds, or as a parameter that itself holds a granted count, so a count
//! flows down a chain of calls (`main` → `bicubic` → `row4` → `texel`). A site
//! that passes anything else, a callee with no site, and a parameter the callee
//! re-binds ([`axle_sema_facts::place::counts::BufferCounts`]) each leave the
//! parameter on its header read.
//!
//! # Which way it errs
//!
//! Towards no grant. A grant is a fact about **every** entry, so one site that
//! passes a count the pass cannot read, or a different one, keeps the header
//! read it would have had without the pass. Recursion never grants: the site
//! inside the cycle passes a parameter that has no count yet.

use std::collections::{BTreeMap, HashMap, HashSet};

use axle_hir_core::ids::{FunctionId, LocalId, ParamId};
use axle_hir_core::stamp::Reason;
use axle_hir_core::ty::{ArraySize, HirType};
use axle_hir_core::verdict::HirFunctionKind;

use axle_hir::expr::{HirCallTarget, HirExpr, HirExprKind};
use axle_hir::program::{HirFunction, HirProgram};
use axle_hir::visitor::{walk_hir_expr, walk_hir_function, walk_hir_lambda, HirVisit};

use axle_sema_decisions::{record, Decision, Outcome, Subject};
use axle_sema_facts::place::counts::{BufferCount, BufferCounts};

use super::len_source::DeclaredCounts;
use crate::hir_analyses::enumerated_calls::EnumeratedCalls;

/// The pass name the journal files its verdicts under.
const PASS_NAME: &str = "entry_buffer_counts";

/// What a call site passes for one parameter.
#[derive(Clone, Copy)]
enum Argument {
    /// A bare local of the caller.
    Local(LocalId),
    /// A bare parameter of the caller.
    Param(ParamId),
    /// Any other expression: its buffer is not named.
    Unnamed,
}

impl Argument {
    fn of(expr: &HirExpr) -> Self {
        match &expr.kind {
            HirExprKind::Local(local) => Argument::Local(*local),
            HirExprKind::Param(param) => Argument::Param(*param),
            _ => Argument::Unnamed,
        }
    }
}

/// One call into an eligible function.
struct Site {
    caller: FunctionId,
    arguments: Vec<Argument>,
}

/// Grant each array parameter the count every caller passes it.
pub(crate) fn run(program: &mut HirProgram) {
    let enumerated = EnumeratedCalls::build(program);
    let eligible: HashSet<FunctionId> = program
        .iter_user_functions()
        .filter(|f| f.kind == HirFunctionKind::Free && enumerated.complete(f.id))
        .filter(|f| !array_parameters(f).is_empty())
        .map(|f| f.id)
        .collect();
    if eligible.is_empty() {
        return;
    }

    let mut sites = SiteCollector::new(&eligible);
    sites.collect(program);
    let SiteCollector {
        sites, unlisted, ..
    } = sites;

    let callers = CallerCounts::of(program, &sites);
    let mut grants: HashMap<FunctionId, BTreeMap<ParamId, u64>> = HashMap::new();
    loop {
        let mut changed = false;
        for f in program.iter_user_functions() {
            if !eligible.contains(&f.id) || unlisted.contains(&f.id) {
                continue;
            }
            let Some(site_list) = sites.get(&f.id) else {
                continue;
            };
            for ArrayParam { position, param } in array_parameters(f) {
                let granted = grants.get(&f.id).and_then(|g| g.get(&param));
                if granted.is_some() || f.entry_buffer_counts.contains_key(&param) {
                    continue;
                }
                let Some(count) = callers.agreed_count(site_list, position, &grants) else {
                    continue;
                };
                grants.entry(f.id).or_default().insert(param, count);
                changed = true;
            }
        }
        if !changed {
            break;
        }
    }

    for f in program.iter_user_functions_mut() {
        let Some(granted) = grants.remove(&f.id) else {
            continue;
        };
        let (fid, parameters) = (f.id, granted.len());
        let mut counts = f.entry_buffer_counts.clone();
        counts.extend(granted);
        f.set_entry_buffer_counts(counts);
        record(move || Decision {
            pass: PASS_NAME,
            function: Some(fid),
            node: None,
            subject: Subject::BoundsCheck,
            outcome: Outcome::Applied(Reason::ParamGrantConstCount),
            detail: format!("every call passes {parameters} array parameter(s) a known count"),
        });
    }
}

/// An array parameter whose length is a header read, and where a call passes it.
struct ArrayParam {
    position: usize,
    param: ParamId,
}

/// The array parameters of `f` whose length is a header read.
fn array_parameters(f: &HirFunction) -> Vec<ArrayParam> {
    f.params
        .iter()
        .enumerate()
        .filter(|(_, param)| {
            matches!(
                &param.ty,
                HirType::Array {
                    size: ArraySize::Dynamic,
                    ..
                }
            )
        })
        .map(|(position, param)| ArrayParam {
            position,
            param: param.id,
        })
        .collect()
}

/// Every call into an eligible function, and the eligible functions some call
/// reached from a body this pass cannot read the arguments of.
struct SiteCollector<'a> {
    eligible: &'a HashSet<FunctionId>,
    sites: HashMap<FunctionId, Vec<Site>>,
    unlisted: HashSet<FunctionId>,
    caller: Option<FunctionId>,
}

impl<'a> SiteCollector<'a> {
    fn new(eligible: &'a HashSet<FunctionId>) -> Self {
        Self {
            eligible,
            sites: eligible.iter().map(|fid| (*fid, Vec::new())).collect(),
            unlisted: HashSet::new(),
            caller: None,
        }
    }

    fn collect(&mut self, program: &HirProgram) {
        for f in &program.functions {
            self.caller = Some(f.id);
            walk_hir_function(self, f);
        }
        // A lambda body names its captures through a table this pass does not
        // read, so a call from one grants nothing.
        self.caller = None;
        for lambda in &program.lambdas {
            walk_hir_lambda(self, lambda);
        }
    }
}

impl HirVisit for SiteCollector<'_> {
    fn visit_expr(&mut self, expr: &HirExpr) {
        if let HirExprKind::Call(call) = &expr.kind {
            if let HirCallTarget::Function(callee) = &call.target {
                if self.eligible.contains(callee) {
                    match self.caller {
                        Some(caller) => self.sites.entry(*callee).or_default().push(Site {
                            caller,
                            arguments: call.args.iter().map(Argument::of).collect(),
                        }),
                        None => {
                            self.unlisted.insert(*callee);
                        }
                    }
                }
            }
        }
        walk_hir_expr(self, expr);
    }
}

/// What each calling body may conclude about the buffers it names.
struct CallerCounts {
    counts: HashMap<FunctionId, BufferCounts>,
    rebound_params: HashMap<FunctionId, HashSet<ParamId>>,
}

impl CallerCounts {
    fn of(program: &HirProgram, sites: &HashMap<FunctionId, Vec<Site>>) -> Self {
        let callers: HashSet<FunctionId> = sites.values().flatten().map(|s| s.caller).collect();
        let mut counts = HashMap::new();
        let mut rebound_params = HashMap::new();
        for f in program
            .iter_user_functions()
            .filter(|f| callers.contains(&f.id))
        {
            let declared = DeclaredCounts::of(&f.body);
            let fixed = declared.fixed();
            counts.insert(f.id, BufferCounts::of_function_with(f, fixed.into_iter()));
            rebound_params.insert(f.id, f.body.binding_writes().params);
        }
        Self {
            counts,
            rebound_params,
        }
    }

    /// The one count every site passes at `position`, or `None` when a site
    /// names no count or two disagree.
    fn agreed_count(
        &self,
        sites: &[Site],
        position: usize,
        grants: &HashMap<FunctionId, BTreeMap<ParamId, u64>>,
    ) -> Option<u64> {
        let mut agreed: Option<u64> = None;
        for site in sites {
            let count = self.count_at(site, position, grants)?;
            match agreed {
                Some(other) if other != count => return None,
                _ => agreed = Some(count),
            }
        }
        agreed
    }

    fn count_at(
        &self,
        site: &Site,
        position: usize,
        grants: &HashMap<FunctionId, BTreeMap<ParamId, u64>>,
    ) -> Option<u64> {
        let counts = self.counts.get(&site.caller)?;
        match site.arguments.get(position)? {
            Argument::Local(local) => match counts.count(*local)? {
                BufferCount::Trusted(count) => Some(count),
                BufferCount::Rebound => None,
            },
            Argument::Param(param) => {
                let rebound = self.rebound_params.get(&site.caller)?.contains(param);
                match (rebound, counts.param_count(*param)) {
                    (true, _) => None,
                    (false, Some(BufferCount::Trusted(count))) => Some(count),
                    (false, _) => grants.get(&site.caller)?.get(param).copied(),
                }
            }
            Argument::Unnamed => None,
        }
    }
}

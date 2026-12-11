//! Every direct call of the program, read once: which function it enters and
//! what each argument offers the proof of its interval.
//!
//! The shape of a call never changes across the seeding tours — only the
//! interval `range` has proven for an argument does, and an [`ArgumentSource`]
//! reads that fresh each time it is asked. So the walk that finds the sites is
//! done here, once, and a tour is a lookup.
//!
//! Entry: a program before the first tour. Exit: [`CallSites`] listing, per
//! callee, one row per call site in walk order. The sites are resolved through
//! [`HirProgram::resolve_call_fid`], the door the completeness oracle agrees
//! with: a call it cannot resolve to one body is not a site, and the oracle
//! refuses that callee's seeding anyway.

use std::collections::HashMap;

use axle_hir_core::ids::{FunctionId, HirNodeId};
use axle_interval::Interval;

use axle_hir::expr::{HirExpr, HirExprKind};
use axle_hir::program::HirProgram;
use axle_hir::visitor::{walk_hir_block, walk_hir_expr, HirVisit};

/// What a call argument offers the proof of its interval, fixed by the site: the
/// node `range` records an interval under, and the literal it is when it is one.
pub(super) struct ArgumentSource {
    node: HirNodeId,
    literal: Option<i128>,
}

impl ArgumentSource {
    fn of(arg: &HirExpr) -> Self {
        Self {
            node: arg.id,
            literal: arg.as_int_literal(),
        }
    }

    /// The proven non-negative interval of the argument: its `range`-recorded
    /// interval when present, or the singleton of a non-negative integer literal.
    /// `None` when unproven — the argument's value could be negative, so the
    /// parameter it feeds must not be seeded from this site.
    ///
    /// A recorded entry is a bound the single reader (`hir_analyses::nonneg_facts`)
    /// accepted where `range::carry` deposited it, so it denotes values that can
    /// exist: the join of the sites cannot be handed a contradiction to widen a
    /// parameter seed from.
    pub(super) fn nonneg_interval(&self, program: &HirProgram) -> Option<Interval> {
        if let Some(interval) = program.nonneg_values.get(&self.node) {
            return Some(*interval);
        }
        self.literal.filter(|n| *n >= 0).map(Interval::constant)
    }
}

/// The direct calls of a program, grouped by the function they enter.
///
/// Two target shapes are recorded, both because their arguments align 1:1 with
/// the callee's parameters: `Call(Function)` — the direct free-function edge — and
/// `Call(Method)`, where the receiver is `args[0]` exactly as `self` is
/// `params[0]`. Nothing else is: a trait-dispatched or indirect call names no
/// single callee, and a target reached that way is refused by the completeness
/// oracle anyway, so a missing row cannot turn into an unsound seed.
pub(super) struct CallSites {
    by_callee: HashMap<FunctionId, Vec<Vec<ArgumentSource>>>,
}

impl CallSites {
    /// Walk every body of `program`, lambdas included — a lambda carries call
    /// sites too, and missing one would call an incomplete set complete.
    pub(super) fn of(program: &HirProgram) -> Self {
        let mut collector = SiteCollector {
            program,
            by_callee: HashMap::new(),
        };
        for f in &program.functions {
            walk_hir_block(&mut collector, &f.body);
        }
        for l in &program.lambdas {
            walk_hir_block(&mut collector, &l.body);
        }
        Self {
            by_callee: collector.by_callee,
        }
    }

    /// One row per call into `callee`: the source of each positional argument.
    /// `None` when nothing calls it directly.
    pub(super) fn entering(&self, callee: FunctionId) -> Option<&[Vec<ArgumentSource>]> {
        self.by_callee.get(&callee).map(Vec::as_slice)
    }
}

struct SiteCollector<'a> {
    program: &'a HirProgram,
    by_callee: HashMap<FunctionId, Vec<Vec<ArgumentSource>>>,
}

impl HirVisit for SiteCollector<'_> {
    fn visit_expr(&mut self, expr: &HirExpr) {
        if let HirExprKind::Call(call) = &expr.kind {
            if let Some(callee) = self.program.resolve_call_fid(&call.target) {
                self.by_callee
                    .entry(callee)
                    .or_default()
                    .push(call.args.iter().map(ArgumentSource::of).collect());
            }
        }
        walk_hir_expr(self, expr);
    }
}

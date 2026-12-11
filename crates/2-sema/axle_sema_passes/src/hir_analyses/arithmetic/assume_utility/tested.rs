//! Which parameter positions a body can act on, across calls.
//!
//! Entry: the whole program. Exit: a [`ParamUses`] table — per function and
//! position, whether the body (or a callee it forwards the value to) reads the
//! value where a bound folds a branch, shows it inert, or cannot be told.
//!
//! The forwarding half is interprocedural because the property composes: a wrapper
//! that does nothing but pass its parameter to a bounds-guarded accessor is exactly
//! as able to use the bound as the accessor is. The edges are collected once
//! ([`ForwardEdges`]) and saturated twice by the kernel — once from the positions
//! that consume, once from the positions that cannot be read — because "argument
//! `k` of this call is my parameter `p`" does not depend on what is already proven.
//! `Consumes` outranks `Unknown`, which outranks `Inert`.
//!
//! # Which way "conservative" runs
//!
//! A parameter is `Inert` only when no path from it reaches a consumer **and** none
//! reaches something unreadable. Anything the pass cannot follow — no edge could be
//! recorded, the flow graph could not be built — leaves the parameter `Unknown`, and
//! the filter keeps the assume for it. The error the opposite way (calling an
//! unreadable path inert) deletes a fact LLVM could have used and nothing reports it.

use std::collections::{HashMap, HashSet};

use axle_hir::expr::{HirCallExpr, HirExpr, HirExprKind};
use axle_hir::program::HirProgram;
use axle_hir::visitor::walk_hir_function;
use axle_hir::visitor::{walk_hir_expr, HirVisit};

use axle_sema_facts::call::param_index::{param_flow_graph, ParamIndex};
use axle_sema_facts::call::resolve::FunctionIndex;
use axle_sema_kernel::dataflow::propagate;
use axle_sema_kernel::graph::cfg::CfgGraph;

use super::verdict::{direct_uses, ParamAliases, ParamUse, ParamUses};

/// The table the module doc's `Exit` names.
pub(super) fn param_uses(program: &HirProgram) -> ParamUses {
    let direct: Vec<Vec<ParamUse>> = program.functions.iter().map(direct_uses).collect();
    let index = ParamIndex::new(program);
    let Ok(mut edges) = param_flow_graph(&index) else {
        // No forwarding edge can be recorded, so a value handed on is unaccounted
        // for: whatever the body does not consume itself is unreadable.
        return table(program, &direct, |_, _, own| match own {
            ParamUse::Consumes => ParamUse::Consumes,
            ParamUse::Inert | ParamUse::Unknown => ParamUse::Unknown,
        });
    };

    let functions = FunctionIndex::new(program);
    let mut consuming: Vec<usize> = Vec::new();
    let mut unreadable: Vec<usize> = Vec::new();
    for (position, (f, own)) in program.functions.iter().zip(&direct).enumerate() {
        for (param, use_) in own.iter().enumerate() {
            let Some(node) = index.of(position, param) else {
                continue;
            };
            match use_ {
                ParamUse::Consumes => consuming.push(node),
                ParamUse::Unknown => unreadable.push(node),
                ParamUse::Inert => {}
            }
        }
        let aliases = ParamAliases::of(f);
        let mut collect = ForwardEdges {
            program,
            caller: position,
            index: &index,
            functions: &functions,
            aliases: &aliases,
            edges: &mut edges,
            unreadable: &mut unreadable,
        };
        walk_hir_function(&mut collect, f);
    }

    let successors = edges.succ();
    let consumes = Reach::from_seeds(&consuming, &successors);
    let unknown = Reach::from_seeds(&unreadable, &successors);
    table(program, &direct, |position, param, _| {
        match index.of(position, param) {
            Some(node) if consumes.contains(node) => ParamUse::Consumes,
            Some(node) if unknown.contains(node) => ParamUse::Unknown,
            Some(_) => ParamUse::Inert,
            None => ParamUse::Unknown,
        }
    })
}

/// Build the table from a per-position rule `(function position, parameter, own
/// verdict) → verdict`.
fn table(
    program: &HirProgram,
    direct: &[Vec<ParamUse>],
    mut verdict: impl FnMut(usize, usize, ParamUse) -> ParamUse,
) -> ParamUses {
    let rows: HashMap<_, _> = program
        .functions
        .iter()
        .zip(direct)
        .enumerate()
        .map(|(position, (f, own))| {
            let row = own
                .iter()
                .enumerate()
                .map(|(param, &use_)| verdict(position, param, use_))
                .collect();
            (f.id, row)
        })
        .collect();
    ParamUses::new(rows)
}

/// The parameter nodes reachable from a seed set along the callee-to-caller edges,
/// in [`ParamIndex`] numbering.
///
/// The kernel walks `u32` nodes while the index and the graph speak `usize`; this
/// is the one place the two meet. The flow graph was built over `index.len()`
/// nodes and refuses a wider one, so every node here fits in `u32`.
struct Reach {
    nodes: HashSet<u32>,
}

impl Reach {
    /// Saturate `seeds` over `successors`. Each round only adds nodes, of which
    /// there are finitely many, so it terminates.
    fn from_seeds(seeds: &[usize], successors: &[Vec<usize>]) -> Self {
        let nodes = propagate(seeds.iter().map(|&s| kernel_node(s)), |n| {
            successors
                .get(n as usize)
                .map_or(&[][..], |targets| targets.as_slice())
                .iter()
                .map(|&target| kernel_node(target))
        });
        Self { nodes }
    }

    fn contains(&self, node: usize) -> bool {
        self.nodes.contains(&kernel_node(node))
    }
}

/// `node` in the kernel's numbering. A node past `u32` cannot exist (the graph
/// would not have been built), and saturating names no node a seed could have.
fn kernel_node(node: usize) -> u32 {
    u32::try_from(node).unwrap_or(u32::MAX)
}

/// Where one caller's forwarding edges and unreadable destinations accumulate.
///
/// The edge is a fact about the body — "argument `k` of this call is my parameter
/// `p`" — so it is recorded once, consulting nothing already proven. A destination
/// that cannot be read makes the caller's parameter [`ParamUse::Unknown`], never
/// inert: an unresolved callee may compare the value against a constant for all
/// this pass can tell.
struct ForwardEdges<'a> {
    program: &'a HirProgram,
    /// Position of the caller in `program.functions`.
    caller: usize,
    index: &'a ParamIndex,
    functions: &'a FunctionIndex,
    aliases: &'a ParamAliases,
    edges: &'a mut CfgGraph<()>,
    /// Caller parameter nodes with a destination this pass could not follow.
    unreadable: &'a mut Vec<usize>,
}

impl ForwardEdges<'_> {
    fn record(&mut self, call: &HirCallExpr) {
        // A constructor is not resolved: its allocation node's arguments are
        // shifted by the implicit receiver, so pairing argument `i` with
        // parameter `i` would judge a bound on a misaligned row.
        let callee_node = self
            .program
            .resolve_call_fid(&call.target)
            .and_then(|callee| self.functions.of(callee));
        for (position, arg) in call.args.iter().enumerate() {
            for param in self.aliases.params_of(arg) {
                let Some(to) = self.index.of(self.caller, param.0 as usize) else {
                    continue;
                };
                // `None` is an unresolved callee or an argument past the callee's
                // arity (a variadic native shim, a mis-resolved target).
                let from = callee_node.and_then(|node| self.index.of(node, position));
                let followed = from.is_some_and(|from| self.edges.add_edge(from, to).is_ok());
                if !followed {
                    self.unreadable.push(to);
                }
            }
        }
    }
}

impl HirVisit for ForwardEdges<'_> {
    fn visit_expr(&mut self, expr: &HirExpr) {
        if let HirExprKind::Call(call) = &expr.kind {
            self.record(call);
        }
        walk_hir_expr(self, expr);
    }
}

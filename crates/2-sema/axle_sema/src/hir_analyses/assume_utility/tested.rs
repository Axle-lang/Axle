//! Which parameter positions a body can actually act on.
//!
//! Entry: the whole program. Exit: per function, the positions whose *value*
//! the body compares, branches on, indexes or divides with — directly, or by
//! handing it to a call position that does.
//!
//! The forwarding half is interprocedural because the property composes: a
//! wrapper that does nothing but pass its parameter to a bounds-guarded
//! accessor is exactly as able to use the bound as the accessor is. The edges
//! are collected once and saturated by the kernel, because "argument `k` of
//! this call is my parameter `p`" is a fact about the body and does not depend
//! on what is already proven.

use std::collections::{HashMap, HashSet};

use axle_hir::visitor::{walk_hir_block, walk_hir_expr, HirVisit};
use axle_hir::{
    ArithOp, FunctionId, HirCallExpr, HirExpr, HirExprKind, HirFunction, HirLValue, HirProgram,
};
use axle_sema_kernel::dataflow::propagate;
use axle_sema_kernel::graph::cfg::CfgGraph;

use crate::hir_shared::call_graph::param_index::{param_flow_graph, ParamIndex};
use crate::hir_shared::call_graph::resolve::FunctionIndex;

use super::{peel_casts, resolve_callee};

/// Per function, the parameter positions whose *value* the body can act on:
/// it compares them, branches on them, indexes or divides with them —
/// directly, or by passing them to a call position that does.
///
/// The forwarding half is a fixpoint because the property composes: a wrapper
/// that does nothing but hand its parameter to a bounds-guarded accessor is
/// exactly as able to use the bound as the accessor is. It terminates because
/// each round only ever adds `(function, position)` pairs, of which there are
/// finitely many.
pub(super) fn tested_params(program: &HirProgram) -> HashMap<FunctionId, HashSet<u32>> {
    let index = ParamIndex::new(program);
    let functions = FunctionIndex::new(program);
    let Ok(mut edges) = param_flow_graph(&index) else {
        // No trustworthy edge, so nothing is proven testable beyond what each
        // body settles alone. Every position keeps its assume — a slower
        // binary, never a lost guard.
        return program
            .functions
            .iter()
            .map(|f| (f.id, directly_tested(f)))
            .collect();
    };
    let mut seeds: Vec<u32> = Vec::new();

    // One walk, not one per round. The forwarding edges do not depend on what
    // is already proven — "argument `k` of this call is my parameter `p`" is a
    // fact about the body — so collecting them once and letting the kernel
    // saturate replaces re-walking every body until nothing moves.
    for (fid, f) in program.functions.iter().enumerate() {
        for pos in directly_tested(f) {
            if let Some(node) = index.of(fid, pos as usize) {
                seeds.push(node as u32);
            }
        }
        let mut collect = ForwardEdges {
            program,
            caller: fid,
            index: &index,
            functions: &functions,
            edges: &mut edges,
        };
        walk_hir_block(&mut collect, &f.body);
    }

    let successors = edges.succ();
    let marked = propagate(seeds, |n| {
        successors
            .get(n as usize)
            .map_or(&[][..], |d| d.as_slice())
            .iter()
            .map(|&t| t as u32)
    });

    index
        .explode(&marked)
        .into_iter()
        .zip(program.functions.iter())
        .map(|(row, f)| {
            let positions = row
                .iter()
                .enumerate()
                .filter_map(|(pos, &on)| on.then_some(pos as u32))
                .collect();
            (f.id, positions)
        })
        .collect()
}

/// The parameter positions `f`'s own body tests, ignoring what its callees do.
fn directly_tested(f: &HirFunction) -> HashSet<u32> {
    // A body-less function (native shim, declare-only) exposes nothing about
    // its parameters. Every position counts as testable, which keeps the
    // assume — the safe direction.
    if f.is_native || (f.body.stmts.is_empty() && f.body.result.is_none()) {
        return (0..f.params.len() as u32).collect();
    }
    let mut w = DirectWalker {
        tested: HashSet::new(),
    };
    walk_hir_block(&mut w, &f.body);
    w.tested
}

/// Collects the parameter positions read in a position that can consume a
/// range fact.
struct DirectWalker {
    tested: HashSet<u32>,
}

impl DirectWalker {
    fn note(&mut self, e: &HirExpr) {
        if let HirExprKind::Param(p) = &peel_casts(e).kind {
            self.tested.insert(p.0);
        }
    }

    fn note_lvalue(&mut self, lv: &HirLValue) {
        if let HirLValue::Index { idx, .. } = lv {
            self.note(idx);
        }
    }

    /// Note the parameter on one side of a comparison, but only when the other
    /// side is a **compile-time constant**.
    ///
    /// What the assume buys at a comparison is a branch LLVM can decide without
    /// executing it, and it can only do that against a constant: knowing
    /// `key ∈ [0, 399998]` decides `key < 0` and decides nothing at all about
    /// `key == self.keys[slot]`. The literal case is the one that pays and the
    /// one the corpus pins — `optimize/nonneg_interval_upper_bound.axle` faults
    /// with `return -1` behind a test against a literal and indexes nothing.
    ///
    /// A length or a field read on the other side is deliberately *not* a
    /// consumer here. `i < self.len` folds only if `self.len` is also known,
    /// which is a relational fact and not something an interval assume carries.
    fn note_compared(&mut self, lhs: &HirExpr, rhs: &HirExpr) {
        if is_int_constant(rhs) {
            self.note(lhs);
        }
        if is_int_constant(lhs) {
            self.note(rhs);
        }
    }
}

/// A compile-time integer, through the casts and the unary negation a literal
/// wears in the HIR (`-1` is `Unary(Neg, IntLiteral(1))`).
fn is_int_constant(e: &HirExpr) -> bool {
    let e = peel_casts(e);
    match &e.kind {
        HirExprKind::IntLiteral(_) | HirExprKind::CharLiteral(_) => true,
        HirExprKind::Unary(u) => {
            matches!(u.op, axle_hir::UnaryOp::Neg) && is_int_constant(&u.operand)
        }
        _ => false,
    }
}

impl HirVisit for DirectWalker {
    /// Enumerated (not `_`) because the wildcard ran against this pass's own
    /// stated direction: an unclassified consuming position left the parameter
    /// out of `tested`, and a parameter absent from `tested` gets its caller's
    /// assume **deleted**. Withholding is the loss this module refuses to take
    /// blind, so a new `HirExprKind` must be classified rather than default to
    /// "cannot use a bound".
    fn visit_expr(&mut self, expr: &HirExpr) {
        match &expr.kind {
            // A prefetch reads no value, writes nothing, allocates nothing and
            // runs no user code: there is nothing here to note. Its address
            // expression is reached by the descent like any other child.
            HirExprKind::Prefetch(_) => {}
            // A comparison against a constant is the direct consumer of a range
            // fact — it is precisely what an assume lets LLVM fold. Against
            // another runtime value it consumes nothing (see
            // [`Self::note_compared`]).
            HirExprKind::CmpBinary(b) => self.note_compared(&b.lhs, &b.rhs),
            // An index carries the bounds guard: a comparison the compiler
            // wrote rather than the author.
            HirExprKind::Index(i) => self.note(&i.idx),
            HirExprKind::Assign(a) => self.note_lvalue(&a.target),
            HirExprKind::Compound(c) => self.note_lvalue(&c.target),
            HirExprKind::IncDec(d) => self.note_lvalue(&d.target),
            // A signed division carries a divisor guard (zero, `INT_MIN / -1`)
            // that a proven range can discharge; the other arithmetic ops wrap,
            // so they carry no guard a bound could fold.
            HirExprKind::ArithBinary(b) => {
                if matches!(b.op, ArithOp::Div | ArithOp::Mod) {
                    self.note(&b.rhs);
                }
            }
            // A range bound is the trip count of the loop built from it: a
            // proven `n` bounds the induction variable, which is what folds the
            // bodies' own guards.
            HirExprKind::RangeBinary(r) => {
                self.note(&r.lo);
                self.note(&r.hi);
            }
            // A typed-array count carries the `RequireNonNegative` runtime
            // check, which a proven non-negative range discharges outright.
            HirExprKind::MallocArray(m) => self.note(&m.count),
            HirExprKind::ArrayRepeat { count, .. } => self.note(count),
            // Positions that store, forward, or compute over the value without
            // a guard to fold against: literals and place reads, wrapping
            // operators, aggregate construction, allocation, the control-flow
            // containers (whose deciding condition is a `CmpBinary` reached by
            // the walk below), concurrency and closure values. A parameter seen
            // only here has nothing to gain from its caller's assume.
            HirExprKind::IntLiteral(_)
            | HirExprKind::LayoutQuery(_)
            | HirExprKind::FloatLiteral(_)
            | HirExprKind::BoolLiteral(_)
            | HirExprKind::CharLiteral(_)
            | HirExprKind::StringLiteral(_)
            | HirExprKind::NullLiteral
            | HirExprKind::Local(_)
            | HirExprKind::Param(_)
            | HirExprKind::Global(_)
            | HirExprKind::Field(_)
            | HirExprKind::SafeField(_)
            | HirExprKind::ArrayLen(_)
            | HirExprKind::ScopedPath { .. }
            | HirExprKind::EnumCtor { .. }
            | HirExprKind::SelfExpr
            | HirExprKind::LogicBinary(_)
            | HirExprKind::BitBinary(_)
            | HirExprKind::StringConcat { .. }
            | HirExprKind::Unary(_)
            | HirExprKind::Call(_)
            | HirExprKind::StackAlloc(_)
            | HirExprKind::ArenaAlloc(_)
            | HirExprKind::HeapAlloc(_)
            | HirExprKind::SharedAlloc(_)
            | HirExprKind::StructInit(_)
            | HirExprKind::ArrayInit(_)
            | HirExprKind::HeapArrayInit { .. }
            | HirExprKind::ArrayConcat { .. }
            | HirExprKind::TupleInit(_)
            | HirExprKind::TupleAccess { .. }
            | HirExprKind::Block(_)
            | HirExprKind::Ternary(_)
            | HirExprKind::Match(_)
            | HirExprKind::MatchType(_)
            | HirExprKind::NullCoalesce(_)
            | HirExprKind::Deref(_)
            | HirExprKind::AddrOf(_)
            | HirExprKind::RefcountInc { .. }
            | HirExprKind::RefcountDec { .. }
            | HirExprKind::ShareOwned(_)
            | HirExprKind::TryUnwrapShared(_)
            | HirExprKind::Downgrade(_)
            | HirExprKind::UpgradeWeak(_)
            | HirExprKind::WeakDec(_)
            | HirExprKind::Cast(_)
            | HirExprKind::TypeCheck(_)
            | HirExprKind::Spawn(_)
            | HirExprKind::AsyncBlock(_)
            | HirExprKind::Await(_)
            | HirExprKind::TaskIsAlive(_)
            | HirExprKind::FutureIsDone(_)
            | HirExprKind::AwaitTimeout(_)
            | HirExprKind::CoroCreate(_)
            | HirExprKind::JoinCreate(_)
            | HirExprKind::Lambda(_)
            | HirExprKind::FnValue(_)
            | HirExprKind::Closure(_)
            | HirExprKind::EnvCapture(_)
            | HirExprKind::Error => {}
        }
        walk_hir_expr(self, expr);
    }
}

/// Propagates testability backwards across one call edge: a bare parameter
/// read handed to a position the callee tests makes that parameter testable in
/// the caller too.
/// Records "my parameter reaches that callee's argument position" as an edge.
///
/// It consults nothing already proven: the edge is a fact about the body, and
/// whether the position is one a callee can act on is what the saturation
/// answers. The earlier shape asked mid-walk, which is why it had to re-walk.
struct ForwardEdges<'a> {
    program: &'a HirProgram,
    caller: usize,
    index: &'a ParamIndex,
    functions: &'a FunctionIndex,
    edges: &'a mut CfgGraph<()>,
}

impl ForwardEdges<'_> {
    fn record(&mut self, call: &HirCallExpr) {
        let Some(callee) = resolve_callee(self.program, &call.target) else {
            // No body to read, so no edge. Nothing is claimed about the
            // caller's parameter either: it keeps whatever its own body
            // established, which is the direction that keeps an assume rather
            // than inventing one.
            return;
        };
        // The shared index, not a scan: this runs once per call site, and a
        // linear search for the callee's row would make the pass quadratic in
        // the program's function count over the whole stdlib.
        let Some(callee_node) = self.functions.of(callee.id) else {
            return;
        };
        for (k, arg) in call.args.iter().enumerate() {
            let HirExprKind::Param(p) = &peel_casts(arg).kind else {
                continue;
            };
            let (Some(from), Some(to)) = (
                self.index.of(callee_node, k),
                self.index.of(self.caller, p.0 as usize),
            ) else {
                continue;
            };
            // A refused edge costs a bound, never a guard: the caller's
            // parameter stays unproven and its assume stays in.
            let _ = self.edges.add_edge(from, to);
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

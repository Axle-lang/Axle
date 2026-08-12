//! Assume-utility filter — withhold the `llvm.assume` a callee cannot act on.
//!
//! Entry: a whole [`HirProgram`] with [`HirProgram::nonneg_values`] filled
//! (`range`, then `nonneg_params`). Exit: [`HirProgram::assume_suppressed`],
//! the subset of those call-argument nodes whose fact is inert, and the same
//! verdict on each argument's own stamped range
//! ([`ProvenRange::ProvenButInert`]).
//!
//! # What the fact is
//!
//! `range` proves an interval for a call argument and codegen turns it into
//! `assume(arg >= lo)` — plus `assume(arg <= hi)` for a finite `hi` — right
//! before the call. Every entry in [`HirProgram::nonneg_values`] is a bound the
//! single reader (`hir_analyses::nonneg_facts`) accepted at the deposit site in
//! `range::carry`, never one it refused, so an argument named here carries a
//! bound about values that can exist: this pass decides whether to *announce* a
//! proof, and never has to decide whether the entry is one. After inlining, those dominate the callee's guards and
//! fold them away. That is worth four instructions per call *when the callee
//! has a guard to fold*. When it has none, the four instructions are the whole
//! result. In `arraylist_intensive` the same stamp lands on
//! `add(list, value)`'s stored element, which the callee only writes to a
//! slot, and on `get(index)` twenty lines down, where it deletes the bounds
//! branch and the nullable box.
//!
//! So the question is not "is this argument an index" but the weaker and more
//! honest one: **can the callee do anything with a bound on this parameter?**
//! A parameter that is indexed with, divided by, allocated by, or compared
//! **against a constant** can; one that is only stored, returned, added to, or
//! compared against another runtime value cannot. That last clause is the one
//! that separates a fold from a wish: an interval decides `key < 0`, and decides
//! nothing whatever about `key == self.keys[slot]`.
//!
//! # Why not the recognisers that already exist
//!
//! Two stamps look like they answer this and do not.
//! [`super::relational::fault_summary`] summarises only a function whose
//! *leading* statement is `if (P) { return null }` / `if (P) { throw … }`, and
//! `HirAccessor::BoundedRead` additionally requires the exact
//! `i < 0 || i >= self.<field>` shape.
//! `optimize/nonneg_interval_upper_bound.axle` — the sample that pins these
//! assumes as load-bearing — calls a function that returns `i32`, faults with
//! `return -1`, tests against a literal, and indexes nothing. Neither
//! recogniser sees it, so keying on either would delete a fact that
//! demonstrably folds a guard.
//!
//! # Which way "conservative" runs
//!
//! Towards emitting. Withholding a fact LLVM needed loses a real bounds
//! elision and shows up as a slower binary, never as a failure, so nothing
//! downstream would report the mistake. This pass therefore only ever names
//! arguments it has positively shown to be inert: everything unresolved keeps
//! its assume — an indirect or trait-dispatched call, a builtin, a
//! constructor, a native function with no body to read. An un-run pass leaves
//! the set empty, which is the emit-everything behaviour exactly.

use std::collections::{HashMap, HashSet};

use axle_hir::visitor::{walk_hir_block, walk_hir_expr, HirVisit};
use axle_hir::{
    ArithOp, FunctionId, HirCallExpr, HirCallTarget, HirExpr, HirExprKind, HirFunction, HirLValue,
    HirNodeId, HirProgram, PassId, ProvenRange, Reason,
};

/// Fill [`HirProgram::assume_suppressed`].
pub(crate) fn run(program: &mut HirProgram) {
    let tested = tested_params(program);
    let inert = inert_arguments(program, &tested);
    // The same verdict on the argument's own stamped range: the bound stays,
    // the announcement is withheld. Narrowing `Proven` to `ProvenButInert`
    // keeps a reader able to tell "nothing was proved here" from "a bound was
    // proved and deliberately not announced", which a second set cannot.
    narrow_inert_arg_ranges(program, &inert);
    program.assume_suppressed = inert;
}

/// Narrow every argument range named by `inert` from `Proven` to
/// [`ProvenRange::ProvenButInert`] — the bound stays, the announcement is
/// withheld.
///
/// Narrowing only, never restoring: `range` assigns each call's whole
/// `arg_ranges` list on the run that fills the set this pass filters, so an
/// argument dropped from `inert` gets its `Proven` back from there, and this
/// pass never has to reconstruct a reason it did not write.
fn narrow_inert_arg_ranges(program: &mut HirProgram, inert: &HashSet<HirNodeId>) {
    if inert.is_empty() {
        return;
    }
    let mut w = InertNarrower { inert };
    for f in &mut program.functions {
        axle_hir::visitor::walk_hir_block_mut(&mut w, &mut f.body);
    }
}

struct InertNarrower<'a> {
    inert: &'a HashSet<HirNodeId>,
}

impl axle_hir::visitor::HirVisitMut for InertNarrower<'_> {
    fn visit_expr(&mut self, expr: &mut HirExpr) {
        if let HirExprKind::Call(call) = &mut expr.kind {
            // The argument ids are read before the summary is borrowed mutably.
            // An absent or empty `arg_ranges` means nothing was proved at this
            // call, and there is nothing to withhold.
            let ids: Vec<HirNodeId> = call.args.iter().map(|a| a.id).collect();
            if let Some(site) = call.effect.site.as_mut() {
                for (arg_id, slot) in ids.iter().zip(site.arg_ranges.iter_mut()) {
                    if !self.inert.contains(arg_id) {
                        continue;
                    }
                    if let ProvenRange::Proven(iv) = slot.value {
                        slot.refine(
                            ProvenRange::ProvenButInert(iv),
                            PassId::AssumeUtility,
                            Reason::ProvenBoundIsInert,
                        );
                    }
                }
            }
        }
        axle_hir::visitor::walk_hir_expr_mut(self, expr);
    }
}

/// Per function, the parameter positions whose *value* the body can act on:
/// it compares them, branches on them, indexes or divides with them —
/// directly, or by passing them to a call position that does.
///
/// The forwarding half is a fixpoint because the property composes: a wrapper
/// that does nothing but hand its parameter to a bounds-guarded accessor is
/// exactly as able to use the bound as the accessor is. It terminates because
/// each round only ever adds `(function, position)` pairs, of which there are
/// finitely many.
fn tested_params(program: &HirProgram) -> HashMap<FunctionId, HashSet<u32>> {
    let mut tested: HashMap<FunctionId, HashSet<u32>> = program
        .functions
        .iter()
        .map(|f| (f.id, directly_tested(f)))
        .collect();

    loop {
        let mut forwarded: Vec<(FunctionId, u32)> = Vec::new();
        for f in &program.functions {
            let mut collector = ForwardCollector {
                program,
                tested: &tested,
                caller: f.id,
                out: &mut forwarded,
            };
            walk_hir_block(&mut collector, &f.body);
        }
        let mut changed = false;
        for (fid, pos) in forwarded {
            changed |= tested.entry(fid).or_default().insert(pos);
        }
        if !changed {
            return tested;
        }
    }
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
struct ForwardCollector<'a> {
    program: &'a HirProgram,
    tested: &'a HashMap<FunctionId, HashSet<u32>>,
    caller: FunctionId,
    out: &'a mut Vec<(FunctionId, u32)>,
}

impl ForwardCollector<'_> {
    fn record(&mut self, call: &HirCallExpr) {
        let Some(callee) = resolve_callee(self.program, &call.target) else {
            return;
        };
        let Some(callee_tested) = self.tested.get(&callee.id) else {
            return;
        };
        for (k, arg) in call.args.iter().enumerate() {
            if callee_tested.contains(&(k as u32)) {
                if let HirExprKind::Param(p) = &peel_casts(arg).kind {
                    self.out.push((self.caller, p.0));
                }
            }
        }
    }
}

impl HirVisit for ForwardCollector<'_> {
    fn visit_expr(&mut self, expr: &HirExpr) {
        if let HirExprKind::Call(call) = &expr.kind {
            self.record(call);
        }
        walk_hir_expr(self, expr);
    }
}

/// Every call-argument node carrying a proven interval whose callee cannot act
/// on it.
fn inert_arguments(
    program: &HirProgram,
    tested: &HashMap<FunctionId, HashSet<u32>>,
) -> HashSet<HirNodeId> {
    let mut w = InertWalker {
        program,
        tested,
        out: HashSet::new(),
    };
    for f in &program.functions {
        walk_hir_block(&mut w, &f.body);
    }
    w.out
}

struct InertWalker<'a> {
    program: &'a HirProgram,
    tested: &'a HashMap<FunctionId, HashSet<u32>>,
    out: HashSet<HirNodeId>,
}

impl HirVisit for InertWalker<'_> {
    fn visit_expr(&mut self, expr: &HirExpr) {
        if let HirExprKind::Call(call) = &expr.kind {
            // An unresolvable callee keeps every assume: with no body to read,
            // nothing has been shown to be inert.
            if let Some(callee) = resolve_callee(self.program, &call.target) {
                if let Some(callee_tested) = self.tested.get(&callee.id) {
                    for (k, arg) in call.args.iter().enumerate() {
                        if self.program.nonneg_values.contains_key(&arg.id)
                            && !callee_tested.contains(&(k as u32))
                        {
                            self.out.insert(arg.id);
                        }
                    }
                }
            }
        }
        walk_hir_expr(self, expr);
    }
}

/// The statically known body behind a call target, or `None` when the callee
/// is not resolvable at compile time.
fn resolve_callee<'a>(program: &'a HirProgram, target: &HirCallTarget) -> Option<&'a HirFunction> {
    match target {
        HirCallTarget::Function(fid) => program.functions.get(fid.0 as usize),
        HirCallTarget::Method { class, method } => program.resolve_method(*class, *method),
        HirCallTarget::TraitMethod { .. }
        | HirCallTarget::Builtin(_)
        | HirCallTarget::Constructor(_)
        | HirCallTarget::VectorBuiltin { .. }
        | HirCallTarget::Indirect(_)
        | HirCallTarget::Import(_) => None,
    }
}

/// Strip value-carrying casts so `(index as i64)` still reads as `index`.
fn peel_casts(e: &HirExpr) -> &HirExpr {
    match &e.kind {
        HirExprKind::Cast(c) => peel_casts(&c.expr),
        _ => e,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axle_common::OwnershipKind;
    use axle_diagnostics::Span;
    use axle_hir::{
        CmpOp, HirBlock, HirCmpBinary, HirParameter, HirStmt, HirStmtKind, HirType, ParamId,
    };
    use axle_sema_kernel::interval::Interval;

    const ARG: u32 = 900;

    fn sp() -> Span {
        Span::new(0, 1)
    }

    fn expr(id: u32, kind: HirExprKind) -> HirExpr {
        HirExpr::new(HirNodeId::new(id), sp(), HirType::I64, kind)
    }

    fn param_read(id: u32, pos: u32) -> HirExpr {
        expr(id, HirExprKind::Param(ParamId::new(pos)))
    }

    /// A callee with one `i64` parameter whose body is `stmts`.
    fn callee(id: u32, stmts: Vec<HirStmt>) -> HirFunction {
        HirFunction {
            id: FunctionId::new(id),
            name: format!("callee{id}"),
            params: vec![HirParameter::new(
                ParamId::new(0),
                "n".into(),
                HirType::I64,
                OwnershipKind::Borrowed,
                sp(),
            )],
            return_type: HirType::I64,
            body: HirBlock::new(stmts, sp()),
            span: sp(),
            ..Default::default()
        }
    }

    /// `if`-free body that merely compares the parameter — enough to make a
    /// range fact actionable.
    fn compares_param() -> Vec<HirStmt> {
        let cmp = expr(
            10,
            HirExprKind::CmpBinary(HirCmpBinary {
                op: CmpOp::Less,
                lhs: Box::new(param_read(11, 0)),
                rhs: Box::new(expr(12, HirExprKind::IntLiteral(0))),
                unified_ty: HirType::I64,
                signedness: Default::default(),
            }),
        );
        vec![HirStmt::new(HirStmtKind::Expression(cmp), sp())]
    }

    /// The same comparison against a **runtime value** instead of a literal.
    /// An interval on the parameter decides nothing about this branch, so the
    /// caller's announcement buys nothing — the distinction the graded verdict
    /// exists for.
    fn compares_param_to_runtime_value() -> Vec<HirStmt> {
        let cmp = expr(
            10,
            HirExprKind::CmpBinary(HirCmpBinary {
                op: CmpOp::Less,
                lhs: Box::new(param_read(11, 0)),
                rhs: Box::new(expr(12, HirExprKind::Local(axle_hir::LocalId::new(3)))),
                unified_ty: HirType::I64,
                signedness: Default::default(),
            }),
        );
        vec![HirStmt::new(HirStmtKind::Expression(cmp), sp())]
    }

    /// A body that only returns the parameter — nothing to fold a bound
    /// against.
    fn returns_param() -> Vec<HirStmt> {
        vec![HirStmt::new(
            HirStmtKind::Return(Some(param_read(20, 0))),
            sp(),
        )]
    }

    /// `main` calling `target` with one argument that carries a proven
    /// interval.
    fn program_calling(target: HirCallTarget, callees: Vec<HirFunction>) -> HirProgram {
        let arg = expr(ARG, HirExprKind::IntLiteral(7));
        let call = expr(
            800,
            HirExprKind::Call(HirCallExpr {
                target,
                args: vec![arg],
                callee_span: sp(),
                effect: Default::default(),
            }),
        );
        let mut p = HirProgram::new();
        p.push_function(HirFunction {
            id: FunctionId::new(0),
            name: "main".into(),
            return_type: HirType::I32,
            body: HirBlock::new(
                vec![HirStmt::new(HirStmtKind::Expression(call), sp())],
                sp(),
            ),
            span: sp(),
            ..Default::default()
        });
        for c in callees {
            p.push_function(c);
        }
        p.nonneg_values
            .insert(HirNodeId::new(ARG), Interval::range(0, 7));
        p
    }

    fn suppressed(p: &mut HirProgram) -> bool {
        run(p);
        p.assume_suppressed.contains(&HirNodeId::new(ARG))
    }

    /// Seed the call's argument range as `range` would, so the narrowing has
    /// something to withhold.
    fn seed_arg_range(p: &mut HirProgram) {
        let HirStmtKind::Expression(e) = &mut p.functions[0].body.stmts[0].kind else {
            unreachable!("the fixture body is one expression statement");
        };
        let HirExprKind::Call(c) = &mut e.kind else {
            unreachable!("the fixture expression is a call");
        };
        c.effect.site_mut().arg_ranges = vec![axle_hir::Stamped::new(
            ProvenRange::Proven(Interval::range(0, 7)),
            PassId::Range,
            Reason::ProvenNonNegativeCount,
        )];
    }

    fn arg_range(p: &HirProgram) -> ProvenRange {
        let HirStmtKind::Expression(e) = &p.functions[0].body.stmts[0].kind else {
            unreachable!("the fixture body is one expression statement");
        };
        let HirExprKind::Call(c) = &e.kind else {
            unreachable!("the fixture expression is a call");
        };
        c.effect.arg_range(0)
    }

    /// The node and the suppression set must say the same thing: an argument
    /// named by the set carries the bound *and* withholds the announcement.
    #[test]
    fn test_assume_utility_node_range_agrees_with_the_suppressed_set() {
        let mut p = program_calling(
            HirCallTarget::Function(FunctionId::new(1)),
            vec![callee(1, returns_param())],
        );
        seed_arg_range(&mut p);
        assert!(suppressed(&mut p));
        assert_eq!(
            arg_range(&p),
            ProvenRange::ProvenButInert(Interval::range(0, 7)),
            "the bound survives; only the announcement is withheld"
        );
        assert_eq!(
            arg_range(&p).interval(),
            Some(Interval::range(0, 7)),
            "an inert bound is still a proven bound"
        );
    }

    /// An argument the callee can act on keeps its announcement — the
    /// direction that loses no elision. A narrowing that swept every argument
    /// would fail here and cost a real bounds fold with nothing reporting it.
    #[test]
    fn test_assume_utility_actionable_argument_keeps_its_announcement() {
        let mut p = program_calling(
            HirCallTarget::Function(FunctionId::new(1)),
            vec![callee(1, compares_param())],
        );
        seed_arg_range(&mut p);
        assert!(!suppressed(&mut p));
        assert_eq!(
            arg_range(&p),
            ProvenRange::Proven(Interval::range(0, 7)),
            "a callee that compares the parameter can fold the bound"
        );
    }

    #[test]
    fn test_assume_utility_stored_param_suppresses_the_argument() {
        let mut p = program_calling(
            HirCallTarget::Function(FunctionId::new(1)),
            vec![callee(1, returns_param())],
        );
        assert!(
            suppressed(&mut p),
            "a parameter the callee only returns cannot consume a bound"
        );
    }

    #[test]
    fn test_assume_utility_param_compared_to_a_literal_keeps_the_argument() {
        let mut p = program_calling(
            HirCallTarget::Function(FunctionId::new(1)),
            vec![callee(1, compares_param())],
        );
        assert!(
            !suppressed(&mut p),
            "a parameter compared against a literal is exactly what an assume folds against"
        );
    }

    /// The other half of the pair, and the one that gives the first its meaning:
    /// the same comparison against a runtime value decides nothing, so the
    /// announcement is withheld. Without the distinction both tests pass on a
    /// rule that keeps every comparison.
    #[test]
    fn test_assume_utility_param_compared_to_a_runtime_value_suppresses_the_argument() {
        let mut p = program_calling(
            HirCallTarget::Function(FunctionId::new(1)),
            vec![callee(1, compares_param_to_runtime_value())],
        );
        assert!(
            suppressed(&mut p),
            "an interval cannot decide a comparison against a value only known at run time"
        );
    }

    /// The conservative direction: no resolvable body means nothing has been
    /// shown to be inert, so the assume stands.
    #[test]
    fn test_assume_utility_indirect_callee_keeps_the_argument() {
        let callee_expr = expr(700, HirExprKind::IntLiteral(0));
        let mut p = program_calling(HirCallTarget::Indirect(Box::new(callee_expr)), vec![]);
        assert!(
            !suppressed(&mut p),
            "an indirect call exposes no body, so no parameter is provably inert"
        );
    }

    /// A native shim has no body to read — same conservative answer.
    #[test]
    fn test_assume_utility_native_callee_keeps_the_argument() {
        let mut native = callee(1, vec![]);
        native.is_native = true;
        let mut p = program_calling(HirCallTarget::Function(FunctionId::new(1)), vec![native]);
        assert!(
            !suppressed(&mut p),
            "a bodiless native callee proves nothing about its parameters"
        );
    }

    /// A parameter used as a range bound (`for (i of 0..n)`) sizes the loop the
    /// induction variable is proven against — every guard in that body folds
    /// against it, so the caller's assume pays. The wildcard classified this
    /// position as inert and deleted the fact.
    #[test]
    fn test_assume_utility_range_bound_param_keeps_the_argument() {
        let range = expr(
            40,
            HirExprKind::RangeBinary(axle_hir::HirRangeBinary {
                inclusive: false,
                lo: Box::new(expr(41, HirExprKind::IntLiteral(0))),
                hi: Box::new(param_read(42, 0)),
                signedness: Default::default(),
            }),
        );
        let mut p = program_calling(
            HirCallTarget::Function(FunctionId::new(1)),
            vec![callee(
                1,
                vec![HirStmt::new(HirStmtKind::Expression(range), sp())],
            )],
        );
        assert!(
            !suppressed(&mut p),
            "a range bound is a consuming position, so the bound must survive"
        );
    }

    /// The mirror on the same shape: a parameter that only lands in an
    /// aggregate is genuinely inert and its assume is dropped.
    #[test]
    fn test_assume_utility_tuple_stored_param_suppresses_the_argument() {
        let tuple = expr(50, HirExprKind::TupleInit(vec![param_read(51, 0)]));
        let mut p = program_calling(
            HirCallTarget::Function(FunctionId::new(1)),
            vec![callee(
                1,
                vec![HirStmt::new(HirStmtKind::Expression(tuple), sp())],
            )],
        );
        assert!(suppressed(&mut p));
    }

    /// Testability composes: a wrapper that only forwards its parameter to a
    /// comparing callee can use the bound just as well.
    #[test]
    fn test_assume_utility_forwarding_wrapper_keeps_the_argument() {
        let forward = expr(
            30,
            HirExprKind::Call(HirCallExpr {
                target: HirCallTarget::Function(FunctionId::new(2)),
                args: vec![param_read(31, 0)],
                callee_span: sp(),
                effect: Default::default(),
            }),
        );
        let wrapper = callee(
            1,
            vec![HirStmt::new(HirStmtKind::Expression(forward), sp())],
        );
        let mut p = program_calling(
            HirCallTarget::Function(FunctionId::new(1)),
            vec![wrapper, callee(2, compares_param())],
        );
        assert!(
            !suppressed(&mut p),
            "the wrapper forwards to a comparing position, so the bound still pays"
        );
    }
}

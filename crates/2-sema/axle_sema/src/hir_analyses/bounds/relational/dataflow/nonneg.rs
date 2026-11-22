//! Non-negativity of locals — the lower-bound witness the relational upper bound
//! needs, for *computed* indices the shared `compute_nonneg_locals` (literal
//! seeds, demoted on any write) misses.
//!
//! A local is non-negative when every value it can hold is `≥ 0`. Proved by a
//! least fixpoint over the definitions (the kernel's [`grow_fixpoint`]), in which
//! a local joins once **every** definition is non-negative under the already-proven
//! set **plus the local itself** — the induction hypothesis: in `let i = 0;
//! i = i + 1`, `i`'s write is non-negative *given* `i` is.
//!
//! # Where the arithmetic comes from
//!
//! From [`transfers`], the one Axle-operator →
//! kernel-interval-transfer table, read through
//! [`crate::hir_analyses::nonneg_facts`]. A proven local is deposited as `[0,
//! type_max]` ([`nonneg_window`]) — the floor it proved, ceilinged by the
//! machine's window — and every operator's result comes back from the kernel's
//! transfers.
//!
//! The **wrap frontier** belongs to the table, not to a rule here: `+`, `-`, `*`
//! and `<<` keep their arithmetic interval only when it wholly fits the result
//! type's window. Two proven-non-negative `i64` locals are `[0, i64::MAX]` each,
//! their sum reaches `2·i64::MAX` and no `i64` holds it — so `a + b` answers ⊤,
//! "nothing proven". A `+` whose operands are bounded enough is kept, the fit check
//! having actually proven the absence of a wrap.
//!
//! Two verdicts are **wider** than a naive per-operator sign rule, both the shared
//! table's and already trusted by [`range`](crate::hir_analyses::bounds::range):
//!
//! - `x % d` with `x ≥ 0` and `d` of unknown sign: LLVM's `srem` / `urem` take the
//!   **dividend's** sign, so `x ≥ 0` settles it. Demanding a non-negative divisor
//!   would hedge against a *floored* `%`, a convention Axle does not have.
//! - A `+`, `-` or `*` of operands bounded tightly enough for the result to fit its
//!   type — the fit check having discharged the wrap.
//!
//! # The one rule the domain cannot state
//!
//! The **self-induction** `slf + c` (`c` a non-negative literal) — a loop counter
//! of a type wide enough that no run reaches the wrap. No interval reasoning
//! reaches it: `[0, +∞) + [1, 1]` fits no window, and the argument is about
//! *bounded execution*, not the value's range. It is consumer policy, so the
//! consumer asks for it by name ([`NonnegPremise::BoundedExecution`]), and it is
//! the only place this module answers a sign question without the kernel.
//! [`NonnegPremise::step_cannot_wrap`] holds the whole condition: a narrow type,
//! a large step, or a start too close to the type's maximum wraps within a run,
//! and the local answers ⊤. The margin is measured from the counter's **starts**
//! — its definitions that do not read it ([`Induction::start_ceiling`]) — because
//! the run's step count is bounded, not the value it began from. A consumer whose
//! wrong answer changes what the program computes rather than which check it
//! keeps asks for [`NonnegPremise::ValuesOnly`], where the rule does not exist.
//!
//! Everything else — a call, a parameter (unknown sign), a cast (may truncate) — is
//! ⊤, and the local is excluded: an unproven index keeps its bounds check.

use std::collections::{HashMap, HashSet};

use axle_hir::visitor::{walk_hir_expr, walk_hir_stmt, HirVisit};
use axle_hir::{
    ArithOp, CompoundOp, HirBlock, HirExpr, HirExprKind, HirLValue, HirStmt, HirStmtKind, IncDecOp,
    LocalId,
};

use axle_hir_facts::int::transfers;
use axle_hir_facts::int::ty_range::int_type_range;
use axle_sema_kernel::dataflow::grow_fixpoint;
use axle_sema_kernel::interval::{Interval, POS_INF};

use super::guarded_steps::GuardedSteps;
use crate::hir_analyses::index_signedness::compute_nonneg_locals;
use crate::hir_analyses::nonneg_facts::{
    interval_proves_nonneg, literal_proves_nonneg, SRC_RELATIONAL,
};

/// The claim this pass deposits for a value it has proven `≥ 0`: a floor of
/// zero, ceilinged by the **type's** own window.
///
/// The ceiling is not a second proof — an `i64` local cannot hold more than
/// `i64::MAX` whatever the program does — but it is load-bearing all the same:
/// the wrap frontier in [`transfers`] refuses any
/// `+`/`-`/`*`/`<<` whose result leaves the window, and an operand claimed as
/// `[0, +∞)` would leave every window, collapsing even the operators that
/// cannot wrap.
///
/// A type with no integer window is a value this pass has no business reasoning
/// about; the floor alone is kept and the wrapping operators over it answer ⊤.
fn nonneg_window(ty: &axle_hir::HirType) -> Interval {
    match int_type_range(ty) {
        Some(Interval::Range { hi, .. }) => Interval::range(0, hi),
        _ => Interval::range(0, POS_INF),
    }
}

/// What a non-negativity proof may rest on. The consumer names it, because the
/// two premises differ in what a wrong `≥ 0` costs it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum NonnegPremise {
    /// The values alone: every definition of a proven local is non-negative
    /// under the proven set, each operator's interval fitting its type's window.
    /// Holds for every run, however long. Asked by a rewrite that changes what
    /// the program computes on a negative value (`x / 2^n` to a logical shift),
    /// where a wrong `≥ 0` is a wrong result.
    ValuesOnly,
    /// The values, plus the self-induction's bounded-execution policy
    /// ([`Self::step_cannot_wrap`]): a counter stepped by a small non-negative
    /// constant is taken never to wrap. Asked by a bounds-check elision.
    BoundedExecution,
}

/// The lower-bound witness every consumer of a body reads: the literal seed set
/// ([`compute_nonneg_locals`]) with the relational proof under `premise`
/// unioned on top, both over `body` as it stands now.
///
/// The one place the two engines meet. Both are recomputed rather than read off
/// [`axle_hir::HirFunction::nonneg_locals`] because a consumer may run before
/// `index_signedness` stamps it (`strength_reduce`, a lambda body) or after a
/// rewrite of the body, and both engines are pure functions of the body handed in.
pub(crate) fn proven_nonneg_locals(body: &HirBlock, premise: NonnegPremise) -> HashSet<LocalId> {
    let mut proven = compute_nonneg_locals(body);
    proven.extend(premise.nonneg_locals(body));
    proven
}

/// Increments of one step a run is assumed unable to make: a counter that would
/// need more of them than this to leave its type's window is taken never to wrap.
///
/// A bound on execution, not on a value — which is why the kernel's interval
/// transfers cannot state it. An `i8`, `i16` or `i32` counter wraps within a
/// run and is refused; an `i64` stepping by a small constant is admitted.
const INDUCTION_STEPS_NEVER_REACHED: i128 = 1 << 40;

/// The local a fixpoint round classifies, assumed non-negative for its own
/// inductive definition, and how high its starts can set it.
#[derive(Debug, Clone, Copy)]
struct Induction {
    local: LocalId,
    /// The highest value a definition that does not read the local can give it,
    /// or `None` when one of those starts is unbounded above. A self-step's
    /// margin to the type's maximum is measured from here: a counter that began
    /// near the top wraps on its first step, however wide its type.
    start_ceiling: Option<i128>,
}

impl NonnegPremise {
    /// Whether repeating `+ step` on a value of `ty` that began at most at
    /// `start_ceiling` is taken never to wrap negative. Under
    /// [`Self::ValuesOnly`] no repetition is: the answer would rest on how long
    /// the program runs. An unbounded start leaves no margin to count steps in.
    fn step_cannot_wrap(
        self,
        ty: &axle_hir::HirType,
        step: i128,
        start_ceiling: Option<i128>,
    ) -> bool {
        if self == NonnegPremise::ValuesOnly {
            return false;
        }
        let Some(start) = start_ceiling else {
            return false;
        };
        let Some(Interval::Range { hi, .. }) = int_type_range(ty) else {
            return false;
        };
        // A zero step is raised to one: the margin stays the conservative one, and no
        // division by zero is asked.
        let step = step.max(1);
        (hi - start) / step >= INDUCTION_STEPS_NEVER_REACHED
    }

    /// The highest value the starts among `defs` — the definitions of `local`
    /// that do not read it — can give it, under the proven `set`. `None` when a
    /// start is unbounded above, or when every definition reads the local.
    fn start_ceiling(self, defs: &[HirExpr], set: &HashSet<u32>, local: LocalId) -> Option<i128> {
        // A start does not read the local, so the hypothesis on it is never consulted.
        let unconstrained = Induction {
            local,
            start_ceiling: None,
        };
        let starts = defs
            .iter()
            .filter(|def| !def.locals_mentioned().contains(&local));

        let mut ceiling = None;
        for start in starts {
            let Interval::Range { hi, .. } = self.interval_of(start, set, unconstrained) else {
                return None;
            };
            if hi == POS_INF {
                return None;
            }
            ceiling = Some(ceiling.map_or(hi, |highest: i128| highest.max(hi)));
        }
        ceiling
    }

    /// The locals proven `≥ 0` under this premise (see the module doc). Sound
    /// to union with `compute_nonneg_locals` for a lower-bound check.
    pub(crate) fn nonneg_locals(self, body: &HirBlock) -> HashSet<LocalId> {
        let mut defs = DefScan {
            defs: HashMap::new(),
            steps: HashMap::new(),
            excluded: HashSet::new(),
            types: HashMap::new(),
            guarded: GuardedSteps::of(body),
        };
        for stmt in &body.stmts {
            defs.visit_stmt(stmt);
        }

        // The block's tail expression is a definition site too: a demoting write
        // parked in `body.result` (`{ …; i = i - 100; arr[i] }`) must reach the
        // exclusion / def scan, or a wrongly-proven `i ≥ 0` elides the lower-bound
        // check over a negative index — a silent OOB.
        if let Some(r) = &body.result {
            defs.visit_expr(r);
        }

        // Least fixpoint, run by the kernel: a local is admitted once every definition is
        // non-negative under the set built so far plus itself. The predicate is monotone in
        // the set (a wider set only turns a `Local` arm from ⊤ into a floor), so the converged
        // set is well defined; the engine bounds termination by the candidate count.
        let candidates: Vec<u32> = defs.defs.keys().map(|l| l.0).collect();
        grow_fixpoint(&candidates, |l, set| {
            let local = LocalId::new(l);

            // Every arm that is not "a definition list, none excluded, all proven" answers
            // `false` — *not proven*, never *negative*: a `true` here elides a lower bound
            // and writes out of bounds, while a `false` only keeps an unneeded check. The
            // candidates come from `defs.defs`' own keys, so `None` is spelled out, not defaulted.
            match defs.defs.get(&local) {
                Some(exprs) if !exprs.is_empty() && !defs.excluded.contains(&local) => {
                    let induction = Induction {
                        local,
                        start_ceiling: self.start_ceiling(exprs, set, local),
                    };
                    defs.steps_cannot_wrap(self, induction)
                        && exprs.iter().all(|e| self.is_nonneg(e, set, induction))
                }
                _ => false,
            }
        })
        .into_iter()
        .map(LocalId::new)
        .collect()
    }
}

/// Per-local defining expressions, the in-place steps, and the exclusion set (a
/// write that cannot preserve non-negativity — an address-of, a decrement, a
/// non-`+=` compound).
struct DefScan {
    defs: HashMap<LocalId, Vec<HirExpr>>,
    /// The largest non-negative literal each local is stepped by in place
    /// (`+= c`, `++`). Whether the step can wrap depends on the local's starts,
    /// which the fixpoint knows and the scan does not.
    steps: HashMap<LocalId, i128>,
    excluded: HashSet<LocalId>,
    /// The declared type of each local the scan met a declaration for: the width
    /// that decides whether an increment can wrap. A local without one (a
    /// parameter written in the body) has no width to judge by.
    types: HashMap<LocalId, axle_hir::HirType>,
    /// The increments a loop header keeps from wrapping: they define nothing and
    /// exclude nothing, whatever the counter's width.
    guarded: GuardedSteps,
}

impl DefScan {
    /// Whether the in-place steps of `induction`'s local keep it `≥ 0`: none,
    /// or a declared width with room for its largest step above its starts.
    fn steps_cannot_wrap(&self, premise: NonnegPremise, induction: Induction) -> bool {
        let Some(&step) = self.steps.get(&induction.local) else {
            return true;
        };
        self.types
            .get(&induction.local)
            .is_some_and(|ty| premise.step_cannot_wrap(ty, step, induction.start_ceiling))
    }

    /// Records `local += step`, keeping the largest step seen.
    fn note_step(&mut self, local: LocalId, step: i128) {
        let largest = self.steps.entry(local).or_insert(step);
        *largest = (*largest).max(step);
    }
}

impl HirVisit for DefScan {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        if let HirStmtKind::VariableDecl(d) = &stmt.kind {
            self.types.insert(d.local, d.ty.clone());
            match d.init.as_ref() {
                Some(init) => self.defs.entry(d.local).or_default().push(init.clone()),
                // An uninitialised local has an unknown first value.
                None => {
                    self.excluded.insert(d.local);
                }
            }
        }
        walk_hir_stmt(self, stmt);
    }

    fn visit_expr(&mut self, expr: &HirExpr) {
        if self.guarded.guards(expr) {
            walk_hir_expr(self, expr);
            return;
        }
        match &expr.kind {
            HirExprKind::Assign(a) => {
                if let HirLValue::Local(l) = &a.target {
                    self.defs.entry(*l).or_default().push((*a.value).clone());
                }
            }
            HirExprKind::Compound(c) => {
                if let HirLValue::Local(l) = &c.target {
                    // `l += k` (k a non-negative literal) is a step the fixpoint
                    // judges against `l`'s starts; every other compound may cross zero.
                    let step = match c.op {
                        CompoundOp::Arith(ArithOp::Add) => literal_proves_nonneg(&c.value),
                        _ => None,
                    };
                    match step {
                        Some(step) => self.note_step(*l, step),
                        None => {
                            self.excluded.insert(*l);
                        }
                    }
                }
            }
            HirExprKind::IncDec(d) => {
                if let HirLValue::Local(l) = &d.target {
                    match d.op {
                        IncDecOp::PreInc | IncDecOp::PostInc => self.note_step(*l, 1),
                        IncDecOp::PreDec | IncDecOp::PostDec => {
                            self.excluded.insert(*l);
                        }
                    }
                }
            }
            HirExprKind::AddrOf(inner) => {
                if let HirExprKind::Local(l) = &inner.kind {
                    self.excluded.insert(*l);
                }
            }
            HirExprKind::IntLiteral(_)
            | HirExprKind::Local(_)
            | HirExprKind::ArrayLen(_)
            | HirExprKind::ArithBinary(_)
            | HirExprKind::BitBinary(_)
            | HirExprKind::LayoutQuery(_)
            | HirExprKind::FloatLiteral(_)
            | HirExprKind::BoolLiteral(_)
            | HirExprKind::CharLiteral(_)
            | HirExprKind::StringLiteral(_)
            | HirExprKind::NullLiteral
            | HirExprKind::Param(_)
            | HirExprKind::Global(_)
            | HirExprKind::Field(_)
            | HirExprKind::SafeField(_)
            | HirExprKind::Index(_)
            | HirExprKind::ScopedPath { .. }
            | HirExprKind::EnumCtor { .. }
            | HirExprKind::SelfExpr
            | HirExprKind::CmpBinary(_)
            | HirExprKind::LogicBinary(_)
            | HirExprKind::RangeBinary(_)
            | HirExprKind::StringConcat { .. }
            | HirExprKind::Unary(_)
            | HirExprKind::Call(_)
            | HirExprKind::StackAlloc(_)
            | HirExprKind::ArenaAlloc(_)
            | HirExprKind::HeapAlloc(_)
            | HirExprKind::SharedAlloc(_)
            | HirExprKind::NewArray(_)
            | HirExprKind::StructInit(_)
            | HirExprKind::ArrayInit(_)
            | HirExprKind::HeapArrayInit { .. }
            | HirExprKind::ArrayRepeat { .. }
            | HirExprKind::ArrayConcat { .. }
            | HirExprKind::TupleInit(_)
            | HirExprKind::TupleAccess { .. }
            | HirExprKind::Block(_)
            | HirExprKind::Ternary(_)
            | HirExprKind::Match(_)
            | HirExprKind::MatchType(_)
            | HirExprKind::NullCoalesce(_)
            | HirExprKind::Deref(_)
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
            | HirExprKind::HandleIsDone(_)
            | HirExprKind::HandleIsAlive(_)
            | HirExprKind::AwaitTimeout(_)
            | HirExprKind::CoroCreate(_)
            | HirExprKind::JoinCreate(_)
            | HirExprKind::Lambda(_)
            | HirExprKind::FnValue(_)
            | HirExprKind::Closure(_)
            | HirExprKind::EnvCapture(_)
            | HirExprKind::Prefetch(_)
            | HirExprKind::Error => {}
        }
        walk_hir_expr(self, expr);
    }
}

impl NonnegPremise {
    /// `true` when `base op step` is the self-induction step `slf + c` (`base ==
    /// slf`, `step` a non-negative literal) of a counter whose type keeps room
    /// for its steps above its starts — a loop counter / accumulator increment.
    /// The one sign fact this module asserts without the interval domain: it
    /// rests on bounded execution ([`Self::step_cannot_wrap`]), which is a
    /// statement about how long the program runs and not about the value's
    /// range, so no transfer function can produce it.
    fn is_induction_step(self, base: &HirExpr, step: &HirExpr, slf: Induction) -> bool {
        matches!(&base.kind, HirExprKind::Local(id) if *id == slf.local)
            && literal_proves_nonneg(step)
                .is_some_and(|c| self.step_cannot_wrap(&base.ty, c, slf.start_ceiling))
    }

    /// `true` when `e` is provably `≥ 0` given the proven-non-negative `set` (local
    /// ids as `u32`, the fixpoint engine's numbering) and the self-hypothesis `slf`.
    ///
    /// The verdict is the one reader's, over an interval the shared operator table
    /// computed — `false` is "not proven", never "negative".
    fn is_nonneg(self, e: &HirExpr, set: &HashSet<u32>, slf: Induction) -> bool {
        interval_proves_nonneg(self.interval_of(e, set, slf), SRC_RELATIONAL)
    }

    /// The interval of `e` under the proven set and the self-hypothesis. Every
    /// operator arm hands its operands to [`transfers`]; nothing
    /// here computes an endpoint.
    fn interval_of(self, e: &HirExpr, set: &HashSet<u32>, slf: Induction) -> Interval {
        match &e.kind {
            HirExprKind::IntLiteral(k) => Interval::constant(*k),
            // A length is a count of elements.
            HirExprKind::ArrayLen(_) => nonneg_window(&e.ty),
            HirExprKind::Local(id) => match *id == slf.local || set.contains(&id.0) {
                true => nonneg_window(&e.ty),
                false => Interval::top(),
            },
            HirExprKind::ArithBinary(b) => {
                // The one consumer-owned exception (see the module doc), tested
                // before the table so the table is never asked a question whose ⊤
                // answer would rest on a premise that does not apply here.
                if matches!(b.op, ArithOp::Add)
                    && (self.is_induction_step(&b.lhs, &b.rhs, slf)
                        || self.is_induction_step(&b.rhs, &b.lhs, slf))
                {
                    return nonneg_window(&e.ty);
                }
                transfers::arith_binary(
                    b.op,
                    self.interval_of(&b.lhs, set, slf),
                    self.interval_of(&b.rhs, set, slf),
                    int_type_range(&e.ty),
                )
            }
            HirExprKind::BitBinary(b) => transfers::bit_binary(
                b,
                self.interval_of(&b.lhs, set, slf),
                self.interval_of(&b.rhs, set, slf),
                int_type_range(&e.ty),
            ),
            HirExprKind::Assign(_)
            | HirExprKind::Compound(_)
            | HirExprKind::IncDec(_)
            | HirExprKind::AddrOf(_)
            | HirExprKind::LayoutQuery(_)
            | HirExprKind::FloatLiteral(_)
            | HirExprKind::BoolLiteral(_)
            | HirExprKind::CharLiteral(_)
            | HirExprKind::StringLiteral(_)
            | HirExprKind::NullLiteral
            | HirExprKind::Param(_)
            | HirExprKind::Global(_)
            | HirExprKind::Field(_)
            | HirExprKind::SafeField(_)
            | HirExprKind::Index(_)
            | HirExprKind::ScopedPath { .. }
            | HirExprKind::EnumCtor { .. }
            | HirExprKind::SelfExpr
            | HirExprKind::CmpBinary(_)
            | HirExprKind::LogicBinary(_)
            | HirExprKind::RangeBinary(_)
            | HirExprKind::StringConcat { .. }
            | HirExprKind::Unary(_)
            | HirExprKind::Call(_)
            | HirExprKind::StackAlloc(_)
            | HirExprKind::ArenaAlloc(_)
            | HirExprKind::HeapAlloc(_)
            | HirExprKind::SharedAlloc(_)
            | HirExprKind::NewArray(_)
            | HirExprKind::StructInit(_)
            | HirExprKind::ArrayInit(_)
            | HirExprKind::HeapArrayInit { .. }
            | HirExprKind::ArrayRepeat { .. }
            | HirExprKind::ArrayConcat { .. }
            | HirExprKind::TupleInit(_)
            | HirExprKind::TupleAccess { .. }
            | HirExprKind::Block(_)
            | HirExprKind::Ternary(_)
            | HirExprKind::Match(_)
            | HirExprKind::MatchType(_)
            | HirExprKind::NullCoalesce(_)
            | HirExprKind::Deref(_)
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
            | HirExprKind::HandleIsDone(_)
            | HirExprKind::HandleIsAlive(_)
            | HirExprKind::AwaitTimeout(_)
            | HirExprKind::CoroCreate(_)
            | HirExprKind::JoinCreate(_)
            | HirExprKind::Lambda(_)
            | HirExprKind::FnValue(_)
            | HirExprKind::Closure(_)
            | HirExprKind::EnvCapture(_)
            | HirExprKind::Prefetch(_)
            | HirExprKind::Error => Interval::top(),
        }
    }
}

#[cfg(test)]
mod tests {
    use axle_ast::Mutability;
    use axle_diagnostics::Span;
    use axle_hir::{
        BitOp, HirArithBinary, HirAssignExpr, HirCompoundExpr, HirIncDecExpr, HirLenSource,
        HirNodeId, HirType, HirVariableDecl, ParamId, ScalarSignedness,
    };

    use super::*;

    /// The premise the bounds consumers ask for, under which every rule here holds.
    const BOUNDED: NonnegPremise = NonnegPremise::BoundedExecution;

    fn node(kind: HirExprKind) -> HirExpr {
        HirExpr::new(HirNodeId::new(0), Span::dummy(), HirType::I64, kind)
    }

    fn local(id: u32) -> HirExpr {
        node(HirExprKind::Local(LocalId::new(id)))
    }

    fn lit(k: i128) -> HirExpr {
        node(HirExprKind::IntLiteral(k))
    }

    fn arith(op: ArithOp, lhs: HirExpr, rhs: HirExpr) -> HirExpr {
        node(HirExprKind::ArithBinary(HirArithBinary {
            div: Default::default(),
            op,
            lhs: Box::new(lhs),
            rhs: Box::new(rhs),
            unified_ty: HirType::I64,
            signedness: ScalarSignedness::Signed,
            exactness: Default::default(),
        }))
    }

    fn bitop(op: BitOp, lhs: HirExpr, rhs: HirExpr) -> HirExpr {
        node(HirExprKind::BitBinary(axle_hir::HirBitBinary {
            op,
            lhs: Box::new(lhs),
            rhs: Box::new(rhs),
            signedness: ScalarSignedness::Signed,
        }))
    }

    fn empty() -> HashSet<u32> {
        HashSet::new()
    }

    /// The hypothesis of a counter every start of which is zero.
    fn from_zero(id: u32) -> Induction {
        Induction {
            local: LocalId::new(id),
            start_ceiling: Some(0),
        }
    }

    #[test]
    fn test_nonneg_modulo_follows_the_dividends_sign() {
        // `i % len` ≥ 0 when the dividend `i` (self) AND the divisor are — sound
        // under either `%` convention.
        let by_len = arith(
            ArithOp::Mod,
            local(0),
            node(HirExprKind::ArrayLen(axle_hir::HirArrayLen {
                receiver: Box::new(local(3)),
                len_source: HirLenSource::Header,
            })),
        );
        assert!(
            BOUNDED.is_nonneg(&by_len, &empty(), from_zero(0)),
            "self % a.length"
        );
        // `i % k` with an unknown-sign divisor `k` IS proven: Axle's `%` lowers
        // to `srem` / `urem`, whose remainder carries the **dividend's** sign,
        // so a non-negative dividend settles it on its own. The hand table
        // refused this, hedging against a floored `%` Axle does not have.
        let by_unknown = arith(ArithOp::Mod, local(0), local(9));
        assert!(
            BOUNDED.is_nonneg(&by_unknown, &empty(), from_zero(0)),
            "a truncated remainder of a non-negative dividend is non-negative"
        );
        // A negative dividend is still unproven — the sign it carries is the
        // one the rule hands to the result.
        let neg_dividend = arith(ArithOp::Mod, lit(-3), local(0));
        assert!(
            !BOUNDED.is_nonneg(&neg_dividend, &empty(), from_zero(0)),
            "-3 % self carries the dividend's sign"
        );
    }

    #[test]
    fn test_nonneg_div_and_mul_need_both_operands() {
        let both = arith(ArithOp::Div, lit(10), local(0));
        assert!(
            BOUNDED.is_nonneg(&both, &empty(), from_zero(0)),
            "10 / self"
        );
        let neg_lit = arith(ArithOp::Mul, lit(-1), local(0));
        assert!(
            !BOUNDED.is_nonneg(&neg_lit, &empty(), from_zero(0)),
            "-1 * self"
        );
    }

    #[test]
    fn test_nonneg_subtraction_of_unbounded_operands_is_never_proven() {
        // `self - 1` may be -1: `self` is `[0, +∞)`, so the difference reaches
        // below zero and the table answers ⊤.
        let e = arith(ArithOp::Sub, local(0), lit(1));
        assert!(
            !BOUNDED.is_nonneg(&e, &empty(), from_zero(0)),
            "self - 1 may be -1"
        );
    }

    #[test]
    fn test_is_nonneg_rejects_overflow_prone_add_mul_keeps_induction() {
        let mut set: HashSet<u32> = HashSet::new();
        set.insert(1); // local#1 assumed non-negative
        set.insert(2);
        let slf = from_zero(9);
        // `a * b` of two non-negatives: NOT proven ≥0 (i64 overflow wraps negative).
        assert!(!BOUNDED.is_nonneg(&arith(ArithOp::Mul, local(1), local(2)), &set, slf));
        // `a + b` of two non-negatives: NOT proven (same wrap risk).
        assert!(!BOUNDED.is_nonneg(&arith(ArithOp::Add, local(1), local(2)), &set, slf));
        // A general `a + literal` where `a` is not the induction local: NOT kept
        // — `a` is unbounded above, so the sum fits no machine window.
        assert!(!BOUNDED.is_nonneg(&arith(ArithOp::Add, local(1), lit(5)), &set, slf));
        // The self-induction step `slf + c` (loop counter / accumulator): kept.
        assert!(BOUNDED.is_nonneg(&arith(ArithOp::Add, local(9), lit(1)), &set, slf));
        assert!(BOUNDED.is_nonneg(&arith(ArithOp::Add, lit(1), local(9)), &set, slf));
        // `a / b`, `a % b` of non-negatives: overflow-safe, kept.
        assert!(BOUNDED.is_nonneg(&arith(ArithOp::Div, local(1), local(2)), &set, slf));
        assert!(BOUNDED.is_nonneg(&arith(ArithOp::Mod, local(1), local(2)), &set, slf));
    }

    /// `a & b` is proven when **either** operand is — the sign bit of the
    /// result is a `0` bit of whichever operand carries one. The kernel's
    /// `Interval::bitand` states exactly that, so this is the one shared
    /// answer rather than a rule spelled here.
    #[test]
    fn test_is_nonneg_bitand_keeps_the_either_operand_rule() {
        let mut set: HashSet<u32> = HashSet::new();
        set.insert(1);
        let slf = from_zero(9);
        assert!(BOUNDED.is_nonneg(&bitop(BitOp::And, local(1), local(7)), &set, slf));
        assert!(BOUNDED.is_nonneg(&bitop(BitOp::And, local(7), local(1)), &set, slf));
        assert!(!BOUNDED.is_nonneg(&bitop(BitOp::And, local(7), local(8)), &set, slf));
    }

    /// **The guard that matters on this pass.** The predicate must never prove
    /// a wrapping operator over an *unbounded* operand — that direction elides
    /// a lower bound and writes out of bounds.
    ///
    /// Reddens if any wrapping operator (`+`, `-`, `*`, `<<`) ever answers
    /// "proven" for operands that are only known `>= 0`: each of these sums,
    /// products and shifts of two `[0, +∞)` values fits no machine window, and
    /// a table that claimed otherwise would be claiming a value that wrapped
    /// negative is still non-negative.
    #[test]
    fn test_is_nonneg_never_proves_a_wrapping_op_over_unbounded_nonnegs() {
        let mut set: HashSet<u32> = HashSet::new();
        set.insert(1);
        set.insert(2);
        let slf = from_zero(9);
        for op in [ArithOp::Add, ArithOp::Sub, ArithOp::Mul] {
            assert!(
                !BOUNDED.is_nonneg(&arith(op, local(1), local(2)), &set, slf),
                "{op:?} of two unbounded non-negatives must stay unproven"
            );
        }
        assert!(
            !BOUNDED.is_nonneg(&bitop(BitOp::Shl, local(1), local(2)), &set, slf),
            "a left shift is a multiply and wraps like one"
        );
    }

    /// The differential guard: over a corpus of expression shapes, the verdict
    /// must match the strict reference table's, or be **stricter**. A `true`
    /// where the reference says `false` is the failure mode this whole pass is
    /// dangerous for — an elided lower bound over a negative index — so the
    /// corpus asserts one direction of implication and names the only two
    /// shapes where answering wider is argued for.
    #[test]
    fn test_is_nonneg_is_never_more_permissive_than_the_strict_reference() {
        let mut set: HashSet<u32> = HashSet::new();
        set.insert(1);
        set.insert(2);
        let slf = from_zero(9);
        let n1 = || local(1);
        let unknown = || local(7);
        let corpus: Vec<HirExpr> = vec![
            lit(0),
            lit(7),
            lit(-1),
            n1(),
            unknown(),
            local(9),
            arith(ArithOp::Add, n1(), local(2)),
            arith(ArithOp::Add, n1(), lit(5)),
            arith(ArithOp::Add, local(9), lit(5)),
            arith(ArithOp::Add, lit(5), local(9)),
            arith(ArithOp::Sub, n1(), lit(1)),
            arith(ArithOp::Sub, n1(), local(2)),
            arith(ArithOp::Mul, n1(), local(2)),
            arith(ArithOp::Mul, lit(-1), n1()),
            arith(ArithOp::Div, n1(), local(2)),
            arith(ArithOp::Div, n1(), unknown()),
            arith(ArithOp::Div, unknown(), n1()),
            arith(ArithOp::Mod, n1(), local(2)),
            arith(ArithOp::Mod, n1(), unknown()),
            arith(ArithOp::Mod, lit(-3), local(2)),
            arith(ArithOp::Add, lit(3), lit(4)),
            arith(ArithOp::Sub, lit(10), lit(3)),
            arith(ArithOp::Mul, lit(6), lit(7)),
            bitop(BitOp::And, n1(), unknown()),
            bitop(BitOp::And, unknown(), unknown()),
            bitop(BitOp::Or, n1(), unknown()),
            bitop(BitOp::Shl, n1(), local(2)),
            arith(ArithOp::Div, arith(ArithOp::Mod, n1(), local(2)), lit(2)),
            // Both operands proven non-negative: the shapes `interval_of`
            // reaches through `int_transfers` and the strict reference has no
            // arm for. Without them the differential ran over the subset that
            // cannot disagree.
            bitop(BitOp::Or, n1(), n1()),
            bitop(BitOp::Xor, n1(), n1()),
            bitop(BitOp::Shr, n1(), n1()),
            arith(ArithOp::Sub, n1(), lit(0)),
            arith(ArithOp::Mul, n1(), lit(0)),
        ];
        let mut licensed_seen = 0;
        for e in &corpus {
            let now = BOUNDED.is_nonneg(e, &set, slf);
            let before = reference_is_nonneg(e, &set, slf);
            if now && !before {
                assert!(
                    widening_is_licensed(e, &set, slf),
                    "the unified predicate proved a shape the strict reference \
                     refuses, and the widening is not one argued for: {:?}",
                    e.kind
                );
                licensed_seen += 1;
            }
        }
        assert!(
            licensed_seen > 0,
            "the corpus must exercise at least one licensed widening, or a \
             predicate that answered `false` to everything would pass this test"
        );
    }

    /// The only two shapes on which the unified predicate may be **stronger**
    /// than the strict reference, each argued in the module doc:
    ///
    /// * `x % d` — `srem` / `urem` give the remainder the dividend's sign, so a
    ///   non-negative dividend settles it whatever `d` is.
    /// * a `+` / `-` / `*` of two literals — the fit check has then actually
    ///   discharged the wrap the blanket refusal was guarding against; `x - 0`
    ///   and `x * 0` for the same reason one step further.
    /// * `|` / `^` / `>>` over two proven non-negatives — none sets a bit above
    ///   the operands' top bit, and the arithmetic shift only shrinks. The
    ///   reference has no arm for them rather than an argument against them.
    ///
    /// Anything else proving where the reference refuses is a regression, not a
    /// gain, and the differential test above says so.
    fn widening_is_licensed(e: &HirExpr, set: &HashSet<u32>, slf: Induction) -> bool {
        let both_nonneg = |l: &HirExpr, r: &HirExpr| {
            reference_is_nonneg(l, set, slf) && reference_is_nonneg(r, set, slf)
        };
        match &e.kind {
            HirExprKind::ArithBinary(b) => match b.op {
                // `x % d`: `srem` / `urem` give the remainder the **dividend's**
                // sign, so the licence rests on a non-negative *dividend* and the
                // divisor is irrelevant. Naming that premise — rather than a bare
                // `true` — is what keeps a regression (a wrongly-proven `-3 % d`)
                // from slipping under the licence: the differential corpus below
                // feeds exactly that shape.
                ArithOp::Mod => reference_is_nonneg(&b.lhs, set, slf),
                // A literal pair: the fit check has discharged the wrap the
                // blanket refusal was guarding. `x - 0` and `x * 0` join it —
                // the identity and the annihilator cannot leave the operand's
                // sign, whatever its magnitude.
                ArithOp::Add | ArithOp::Sub | ArithOp::Mul => {
                    (b.lhs.as_int_literal().is_some() && b.rhs.as_int_literal().is_some())
                        || (both_nonneg(&b.lhs, &b.rhs) && b.rhs.as_int_literal() == Some(0))
                }
                ArithOp::Div => false,
            },
            // Bitwise over two non-negatives. `|` and `^` set no bit above the
            // top bit of either operand, so the sign bit stays clear; `>>` is
            // arithmetic and only shrinks a magnitude. Each is an operator the
            // reference has no arm for rather than one it argues against.
            HirExprKind::BitBinary(b) => match b.op {
                BitOp::Or | BitOp::Xor | BitOp::Shr | BitOp::Ushr => both_nonneg(&b.lhs, &b.rhs),
                BitOp::And | BitOp::Shl => false,
            },
            _ => false,
        }
    }

    /// A deliberately naive per-operator sign table — the **strict reference**
    /// the differential test measures the real predicate against, and nothing
    /// else. It lives in the test module and must stay there: its value is that
    /// it is independent of [`interval_of`], so a defect they shared would still
    /// show up as a disagreement.
    fn reference_is_nonneg(e: &HirExpr, set: &HashSet<u32>, slf: Induction) -> bool {
        match &e.kind {
            HirExprKind::IntLiteral(k) => *k >= 0,
            HirExprKind::ArrayLen(_) => true,
            HirExprKind::Local(id) => *id == slf.local || set.contains(&id.0),
            HirExprKind::ArithBinary(b) => match b.op {
                ArithOp::Div | ArithOp::Mod => {
                    reference_is_nonneg(&b.lhs, set, slf) && reference_is_nonneg(&b.rhs, set, slf)
                }
                ArithOp::Add => {
                    BOUNDED.is_induction_step(&b.lhs, &b.rhs, slf)
                        || BOUNDED.is_induction_step(&b.rhs, &b.lhs, slf)
                }
                ArithOp::Mul | ArithOp::Sub => false,
            },
            HirExprKind::BitBinary(b) if matches!(b.op, BitOp::And) => {
                reference_is_nonneg(&b.lhs, set, slf) || reference_is_nonneg(&b.rhs, set, slf)
            }
            _ => false,
        }
    }

    /// A local seeded non-negative (`let i = 5`) but demoted (`i = i - 100`) in a
    /// write parked in the block **tail expression** (`body.result`) must not be
    /// proven `≥ 0`. Reddens without the `body.result` scan: the tail write is
    /// missed, `i`'s only seen def is the `5`, and `i` is wrongly admitted — a
    /// false `≥ 0` that elides the lower-bound check over `i - 100 = -95`.
    #[test]
    fn test_nonneg_locals_excludes_a_local_demoted_in_the_block_tail() {
        use axle_hir::{
            HirAssignExpr, HirBlock, HirNodeId, HirStmt, HirStmtKind, HirType, HirVariableDecl,
        };

        let decl = HirStmt::new(
            HirStmtKind::VariableDecl(HirVariableDecl {
                local: LocalId::new(0),
                name: "i".into(),
                ty: HirType::I64,
                init: Some(lit(5)),
                mutability: Mutability::Immutable,
            }),
            Span::dummy(),
        );
        let mut body = HirBlock::new(vec![decl], Span::dummy());
        // The demoting write lives ONLY in the tail expression.
        body.result = Some(Box::new(HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I64,
            HirExprKind::Assign(HirAssignExpr {
                target: HirLValue::Local(LocalId::new(0)),
                value: Box::new(arith(ArithOp::Sub, local(0), lit(100))),
            }),
        )));
        assert!(
            !BOUNDED.nonneg_locals(&body).contains(&LocalId::new(0)),
            "a local demoted `i = i - 100` in the block tail must not be proven ≥ 0"
        );
    }

    /// The fixpoint still reaches a chain: `let a = 0; let b = a % 4;` proves
    /// `b` only once `a` is in the set, which takes a second round of the
    /// kernel engine.
    #[test]
    fn test_nonneg_locals_admits_a_local_that_needs_a_second_round() {
        use axle_hir::{HirBlock, HirStmt, HirStmtKind, HirType, HirVariableDecl};
        let decl = |id: u32, init: HirExpr| {
            HirStmt::new(
                HirStmtKind::VariableDecl(HirVariableDecl {
                    local: LocalId::new(id),
                    name: format!("v{id}"),
                    ty: HirType::I64,
                    init: Some(init),
                    mutability: Mutability::Immutable,
                }),
                Span::dummy(),
            )
        };
        // Declared in the order that forces the re-scan: `b` is seen first.
        let body = HirBlock::new(
            vec![
                decl(1, arith(ArithOp::Mod, local(0), lit(4))),
                decl(0, lit(0)),
            ],
            Span::dummy(),
        );
        let out = BOUNDED.nonneg_locals(&body);
        assert!(out.contains(&LocalId::new(0)));
        assert!(out.contains(&LocalId::new(1)));
    }

    fn param(id: u32) -> HirExpr {
        node(HirExprKind::Param(ParamId::new(id)))
    }

    fn let_decl(id: u32, init: Option<HirExpr>) -> HirStmt {
        HirStmt::new(
            HirStmtKind::VariableDecl(HirVariableDecl {
                local: LocalId::new(id),
                name: format!("v{id}"),
                ty: HirType::I64,
                init,
                mutability: Mutability::Immutable,
            }),
            Span::dummy(),
        )
    }

    fn effect_stmt(e: HirExpr) -> HirStmt {
        HirStmt::new(HirStmtKind::Expression(e), Span::dummy())
    }

    fn assign_local(id: u32, value: HirExpr) -> HirExpr {
        node(HirExprKind::Assign(HirAssignExpr {
            target: HirLValue::Local(LocalId::new(id)),
            value: Box::new(value),
        }))
    }

    fn body_of(stmts: Vec<HirStmt>) -> HirBlock {
        HirBlock::new(stmts, Span::dummy())
    }

    fn is_proven_nonneg(body: &HirBlock, id: u32) -> bool {
        BOUNDED.nonneg_locals(body).contains(&LocalId::new(id))
    }

    const COUNTER: u32 = 0;
    const LARGE_STEP: i128 = 1 << 30;

    fn counter_decl(ty: HirType) -> HirStmt {
        counter_decl_from(ty, lit(0))
    }

    fn counter_decl_from(ty: HirType, start: HirExpr) -> HirStmt {
        HirStmt::new(
            HirStmtKind::VariableDecl(HirVariableDecl {
                local: LocalId::new(COUNTER),
                name: "counter".into(),
                ty,
                init: Some(start),
                mutability: Mutability::Mutable,
            }),
            Span::dummy(),
        )
    }

    fn counter_compound(step: i128) -> HirStmt {
        effect_stmt(node(HirExprKind::Compound(HirCompoundExpr {
            op: CompoundOp::Arith(ArithOp::Add),
            target: HirLValue::Local(LocalId::new(COUNTER)),
            value: Box::new(lit(step)),
        })))
    }

    fn counter_increment() -> HirStmt {
        effect_stmt(node(HirExprKind::IncDec(HirIncDecExpr {
            target: HirLValue::Local(LocalId::new(COUNTER)),
            op: IncDecOp::PostInc,
        })))
    }

    fn counter_assign(ty: HirType, step: i128) -> HirStmt {
        let mut sum = arith(ArithOp::Add, local(COUNTER), lit(step));
        sum.ty = ty.clone();
        if let HirExprKind::ArithBinary(b) = &mut sum.kind {
            b.lhs.ty = ty;
        }
        effect_stmt(assign_local(COUNTER, sum))
    }

    #[test]
    fn test_nonneg_locals_refuses_a_narrow_counter_that_wraps_within_a_run() {
        for ty in [HirType::I8, HirType::I16, HirType::I32] {
            let by_compound = body_of(vec![counter_decl(ty.clone()), counter_compound(1)]);
            let by_increment = body_of(vec![counter_decl(ty.clone()), counter_increment()]);
            let by_assign = body_of(vec![counter_decl(ty.clone()), counter_assign(ty, 1)]);
            assert!(!is_proven_nonneg(&by_compound, COUNTER), "`+= 1`");
            assert!(!is_proven_nonneg(&by_increment, COUNTER), "`++`");
            assert!(!is_proven_nonneg(&by_assign, COUNTER), "`= self + 1`");
        }
    }

    /// The self-induction is the bounded-execution policy and nothing else: a
    /// consumer asking for the values alone gets no counter stepped by `+`, `+=`
    /// or `++`, while a local every definition proves non-negative on its own
    /// (`i = i % 4`) is the same answer under both premises.
    #[test]
    fn test_nonneg_locals_values_only_refuses_every_self_induction() {
        let values_only = NonnegPremise::ValuesOnly;
        for body in [
            body_of(vec![counter_decl(HirType::I64), counter_compound(1)]),
            body_of(vec![counter_decl(HirType::I64), counter_increment()]),
            body_of(vec![
                counter_decl(HirType::I64),
                counter_assign(HirType::I64, 1),
            ]),
        ] {
            assert!(BOUNDED
                .nonneg_locals(&body)
                .contains(&LocalId::new(COUNTER)));
            assert!(!values_only
                .nonneg_locals(&body)
                .contains(&LocalId::new(COUNTER)));
        }
        let by_remainder = body_of(vec![
            let_decl(0, Some(lit(0))),
            effect_stmt(assign_local(0, arith(ArithOp::Mod, local(0), lit(4)))),
        ]);
        assert!(values_only
            .nonneg_locals(&by_remainder)
            .contains(&LocalId::new(0)));
    }

    #[test]
    fn test_nonneg_locals_keeps_a_wide_counter_stepping_by_a_small_constant() {
        let by_compound = body_of(vec![counter_decl(HirType::I64), counter_compound(1)]);
        let by_increment = body_of(vec![counter_decl(HirType::I64), counter_increment()]);
        let by_assign = body_of(vec![
            counter_decl(HirType::I64),
            counter_assign(HirType::I64, 1),
        ]);
        assert!(is_proven_nonneg(&by_compound, COUNTER), "`+= 1`");
        assert!(is_proven_nonneg(&by_increment, COUNTER), "`++`");
        assert!(is_proven_nonneg(&by_assign, COUNTER), "`= self + 1`");
    }

    #[test]
    fn test_nonneg_locals_refuses_a_step_large_enough_to_wrap_a_wide_counter() {
        let huge = i128::from(i64::MAX) / 2;
        for step in [LARGE_STEP * LARGE_STEP, huge] {
            let by_compound = body_of(vec![counter_decl(HirType::I64), counter_compound(step)]);
            let by_assign = body_of(vec![
                counter_decl(HirType::I64),
                counter_assign(HirType::I64, step),
            ]);
            assert!(!is_proven_nonneg(&by_compound, COUNTER), "`+= {step}`");
            assert!(!is_proven_nonneg(&by_assign, COUNTER), "`= self + {step}`");
        }
    }

    /// A start close to the type's maximum wraps on the first step, however wide
    /// the type and small the step: the margin is counted from where the counter
    /// began, not from zero.
    #[test]
    fn test_nonneg_locals_refuses_a_counter_started_near_its_maximum() {
        let near_max = i128::from(i64::MAX) - 999;
        for (step, by) in [(1001, "`+= 1001`"), (1, "`+= 1`")] {
            let by_compound = body_of(vec![
                counter_decl_from(HirType::I64, lit(near_max)),
                counter_compound(step),
            ]);
            let by_assign = body_of(vec![
                counter_decl_from(HirType::I64, lit(near_max)),
                counter_assign(HirType::I64, step),
            ]);
            assert!(!is_proven_nonneg(&by_compound, COUNTER), "{by}");
            assert!(!is_proven_nonneg(&by_assign, COUNTER), "`= self + {step}`");
        }
        let by_increment = body_of(vec![
            counter_decl_from(HirType::I64, lit(i128::from(i64::MAX))),
            counter_increment(),
        ]);
        assert!(!is_proven_nonneg(&by_increment, COUNTER), "`++`");
    }

    /// A start no literal bounds leaves no margin to count steps in: a counter
    /// that began from another proven local, whose ceiling is the type's maximum,
    /// is refused, while a start far below the maximum keeps its step.
    #[test]
    fn test_nonneg_locals_measures_the_step_margin_from_the_starts() {
        const START: u32 = 1;
        const MODERATE_START: i128 = 1000;
        let from_a_local = body_of(vec![
            let_decl(START, Some(lit(0))),
            counter_decl_from(HirType::I64, local(START)),
            counter_compound(1),
        ]);
        let from_a_moderate_literal = body_of(vec![
            counter_decl_from(HirType::I64, lit(MODERATE_START)),
            counter_compound(1),
        ]);
        assert!(is_proven_nonneg(&from_a_local, START));
        assert!(!is_proven_nonneg(&from_a_local, COUNTER));
        assert!(is_proven_nonneg(&from_a_moderate_literal, COUNTER));
    }

    #[test]
    fn test_is_nonneg_division_by_an_unknown_sign_divisor_is_not_proven() {
        let mut set: HashSet<u32> = HashSet::new();
        set.insert(1);
        let slf = from_zero(9);
        assert!(
            !BOUNDED.is_nonneg(&arith(ArithOp::Div, local(1), local(7)), &set, slf),
            "a divisor of unknown sign can flip the quotient negative"
        );
        assert!(
            BOUNDED.is_nonneg(&arith(ArithOp::Div, local(1), lit(2)), &set, slf),
            "a non-negative dividend over a positive literal stays non-negative"
        );
    }

    #[test]
    fn test_is_nonneg_or_with_an_unknown_operand_is_not_proven() {
        let mut set: HashSet<u32> = HashSet::new();
        set.insert(1);
        assert!(
            !BOUNDED.is_nonneg(&bitop(BitOp::Or, local(1), local(7)), &set, from_zero(9)),
            "an unknown operand can set the sign bit through `|`"
        );
    }

    #[test]
    fn test_is_nonneg_shift_right_of_a_negative_value_is_not_proven() {
        let set: HashSet<u32> = HashSet::new();
        assert!(
            !BOUNDED.is_nonneg(&bitop(BitOp::Shr, lit(-8), local(1)), &set, from_zero(9)),
            "an arithmetic shift keeps the sign of a negative operand"
        );
    }

    #[test]
    fn test_nonneg_locals_refuses_a_local_assigned_a_negative_literal() {
        let body = body_of(vec![
            let_decl(0, Some(lit(0))),
            effect_stmt(assign_local(0, lit(-1))),
        ]);
        assert!(
            !is_proven_nonneg(&body, 0),
            "a later write of a negative value breaks the floor"
        );
    }

    #[test]
    fn test_nonneg_locals_admits_a_local_reassigned_a_nonneg_literal() {
        let body = body_of(vec![
            let_decl(0, Some(lit(0))),
            effect_stmt(assign_local(0, lit(5))),
        ]);
        assert!(is_proven_nonneg(&body, 0));
    }

    #[test]
    fn test_nonneg_locals_refuses_a_local_decremented() {
        let body = body_of(vec![
            let_decl(0, Some(lit(0))),
            effect_stmt(node(HirExprKind::IncDec(HirIncDecExpr {
                target: HirLValue::Local(LocalId::new(0)),
                op: IncDecOp::PostDec,
            }))),
        ]);
        assert!(
            !is_proven_nonneg(&body, 0),
            "a decrement can cross zero from the floor"
        );
    }

    #[test]
    fn test_nonneg_locals_admits_a_local_incremented() {
        let body = body_of(vec![
            let_decl(0, Some(lit(0))),
            effect_stmt(node(HirExprKind::IncDec(HirIncDecExpr {
                target: HirLValue::Local(LocalId::new(0)),
                op: IncDecOp::PostInc,
            }))),
        ]);
        assert!(is_proven_nonneg(&body, 0));
    }

    #[test]
    fn test_nonneg_locals_refuses_a_local_compound_added_a_negative_literal() {
        let body = body_of(vec![
            let_decl(0, Some(lit(0))),
            effect_stmt(node(HirExprKind::Compound(HirCompoundExpr {
                op: CompoundOp::Arith(ArithOp::Add),
                target: HirLValue::Local(LocalId::new(0)),
                value: Box::new(lit(-5)),
            }))),
        ]);
        assert!(
            !is_proven_nonneg(&body, 0),
            "`+=` of a negative amount is not a preserving step"
        );
    }

    #[test]
    fn test_nonneg_locals_admits_a_local_compound_added_a_nonneg_literal() {
        let body = body_of(vec![
            let_decl(0, Some(lit(0))),
            effect_stmt(node(HirExprKind::Compound(HirCompoundExpr {
                op: CompoundOp::Arith(ArithOp::Add),
                target: HirLValue::Local(LocalId::new(0)),
                value: Box::new(lit(3)),
            }))),
        ]);
        assert!(is_proven_nonneg(&body, 0));
    }

    #[test]
    fn test_nonneg_locals_refuses_a_local_whose_address_is_taken() {
        let body = body_of(vec![
            let_decl(0, Some(lit(0))),
            effect_stmt(node(HirExprKind::AddrOf(Box::new(local(0))))),
        ]);
        assert!(
            !is_proven_nonneg(&body, 0),
            "a write through an alias is invisible to the definition scan"
        );
    }

    #[test]
    fn test_nonneg_locals_refuses_an_uninitialised_local_later_assigned() {
        let body = body_of(vec![
            let_decl(0, None),
            effect_stmt(assign_local(0, lit(0))),
        ]);
        assert!(
            !is_proven_nonneg(&body, 0),
            "an uninitialised local has an unknown first value"
        );
    }

    #[test]
    fn test_nonneg_locals_admits_a_self_incrementing_counter() {
        let body = body_of(vec![
            let_decl(0, Some(lit(0))),
            effect_stmt(assign_local(0, arith(ArithOp::Add, local(0), lit(1)))),
        ]);
        assert!(
            is_proven_nonneg(&body, 0),
            "a counter stepped by a non-negative literal is kept by the induction rule"
        );
    }

    #[test]
    fn test_nonneg_locals_refuses_a_local_initialised_from_a_parameter() {
        let body = body_of(vec![let_decl(0, Some(param(0)))]);
        assert!(
            !is_proven_nonneg(&body, 0),
            "a parameter has an unknown sign"
        );
    }

    #[test]
    fn test_nonneg_locals_admits_a_local_initialised_from_an_array_length() {
        let length = node(HirExprKind::ArrayLen(axle_hir::HirArrayLen {
            receiver: Box::new(local(3)),
            len_source: HirLenSource::Header,
        }));
        let body = body_of(vec![let_decl(0, Some(length))]);
        assert!(
            is_proven_nonneg(&body, 0),
            "a length is a count of elements"
        );
    }
}

//! Loop-invariance analysis for LICM.
//!
//! Three questions, answered over a loop body: which locals / params does
//! the body *change or own* (so a value built from them is not invariant)
//! — [`collect`] — is a given initialiser a pure arithmetic tree whose
//! operations cannot trap (a division the stamps do not clear, an unproven
//! overflow under a trapping policy) and whose operands all come from
//! **outside** the loop —
//! [`is_hoistable_init`] + [`operands_all_external`] — and is a `Call`
//! target proven pure, non-throwing and (unless the trap would fire first
//! anyway) unable to abort, so the whole call may join it —
//! [`is_hoistable_call`]. [`SubexprExtractor`] is the wider-tree sibling
//! of the whole-`let` hoist: it pulls a hoistable arithmetic sub-term out
//! of a larger, still-variant expression instead of requiring the whole
//! statement to qualify.

use std::collections::{HashMap, HashSet};
use std::mem;

use axle_common::Mutability;
use axle_hir_core::ids::{FunctionId, LocalId, ParamId};
use axle_hir_core::ops::{ArithOp, UnaryOp};
use axle_hir_core::verdict::{ArithOverflow, MemoryEffect, PlainOverflow, PurityInfo};

use axle_hir::expr::{HirExpr, HirExprKind};
use axle_hir::program::NodeIdAllocator;
use axle_hir::query::record_binding_write;
use axle_hir::stmt::{HirBlock, HirForPattern, HirStmt, HirStmtKind, HirVariableDecl};
use axle_hir::visitor::{walk_hir_expr, HirVisit};

use super::load_hoist::{computes_something, contains_trapping_load};
use crate::hir_passes::write_effects::{AddressOf, MemoryWriteFinder};
use crate::hir_passes::LocalMinter;

/// The locals / params a loop body reassigns or address-takes, plus the
/// locals it declares. A value is loop-invariant-from-outside only if it
/// reads none of these (nor the induction local, folded in by the caller).
#[derive(Default)]
pub(super) struct LoopDeps {
    pub mutated_locals: HashSet<LocalId>,
    pub mutated_params: HashSet<ParamId>,
    pub body_decls: HashSet<LocalId>,
}

/// Collect the dependency sets for `body` (descends into nested blocks /
/// loops so a write buried in an inner scope is still seen). The locals the
/// body binds are [`HirBlock::bound_locals`]: a `match` arm's or a `catch`
/// clause's binder is a body-local name too.
pub(super) fn collect(body: &HirBlock) -> LoopDeps {
    let mut c = Collector {
        deps: LoopDeps {
            body_decls: body.locals_bound_within(),
            ..LoopDeps::default()
        },
    };
    c.visit_block(body);
    c.deps
}

struct Collector {
    deps: LoopDeps,
}

impl HirVisit for Collector {
    fn visit_expr(&mut self, expr: &HirExpr) {
        record_binding_write(
            expr,
            &mut self.deps.mutated_locals,
            &mut self.deps.mutated_params,
        );
        walk_hir_expr(self, expr);
    }
}

/// Fold the writes performed by a standalone expression into `deps`.
///
/// A C-style `for`'s `update` slot (`i = i + 1`, `i++`) reassigns the
/// induction counter — and may write more — but lives outside
/// `body.stmts`, so [`collect`] never sees it. This applies the same
/// `record_binding_write` rule the body walk uses, so the caller can fold
/// the update's writes in before partitioning the body.
pub(super) fn add_expr_writes(expr: &HirExpr, deps: &mut LoopDeps) {
    let mut w = ExprWrites { deps };
    w.visit_expr(expr);
}

struct ExprWrites<'a> {
    deps: &'a mut LoopDeps,
}

impl HirVisit for ExprWrites<'_> {
    fn visit_expr(&mut self, expr: &HirExpr) {
        record_binding_write(
            expr,
            &mut self.deps.mutated_locals,
            &mut self.deps.mutated_params,
        );
        walk_hir_expr(self, expr);
    }
}

/// Fold a `for-of` induction pattern's bound local(s) into the loop's
/// variant set — they change every iteration. Takes the whole
/// [`LoopDeps`] carrier (not its `mutated_locals` field) so the
/// "an induction is a variant local" decision lives entirely here,
/// not split across the caller in `mod.rs`.
pub(super) fn add_induction(pattern: &HirForPattern, deps: &mut LoopDeps) {
    deps.mutated_locals.extend(pattern.locals().iter().copied());
}

/// `true` when `e` is a non-trivial, side-effect-free arithmetic tree
/// safe to hoist out of a loop: it computes (has an operator at the
/// root), reads no memory (`is_pure_arith_leaf`), and cannot trap — a
/// `Div` / `Mod` that `HirArithBinary::division_cannot_trap` does not clear is
/// excluded, so hoisting never moves a trap ahead of a guard or into a zero-trip
/// loop.
///
/// Integer overflow is a trap exactly where `ArithOverflow::PLAIN_OPERATOR` makes
/// the plain operator trap: an exact `+ - *` that no analysis proved to stay
/// inside its window is then excluded for the same reason. A wrapping,
/// saturating, reporting or proven operation always has a result, and its flag
/// or instruction moves with the node.
pub(super) fn is_hoistable_init(e: &HirExpr) -> bool {
    hoistable_init(e, OverflowTraps::Refused)
}

/// [`is_hoistable_init`], also accepting an exact `+ - *` no analysis proved to
/// fit. Sound only for a statement certain to run first on the loop's first
/// iteration (`first_iteration`): the trap then fires at the same point of the
/// run as before, once, instead of every iteration. A `Div` / `Mod` or a
/// negation that can trap stays refused.
pub(super) fn is_hoistable_trapping_init(e: &HirExpr) -> bool {
    hoistable_init(e, OverflowTraps::Carried)
}

/// Whether a hoist may carry an unproven exact `+ - *` out of the loop.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum OverflowTraps {
    /// The hoist moves no overflow trap: the check stays where it ran.
    Refused,
    /// The hoist is certain to run the trap first, so it may move it.
    Carried,
}

/// The hoist question under the language's plain-operator policy.
fn hoistable_init(e: &HirExpr, overflow: OverflowTraps) -> bool {
    hoistable_init_under(e, overflow, ArithOverflow::PLAIN_OPERATOR)
}

/// The hoist question under an explicit overflow `policy`, so each policy's
/// answer can be asked whatever the language chose.
pub(super) fn hoistable_init_under(
    e: &HirExpr,
    overflow: OverflowTraps,
    policy: PlainOverflow,
) -> bool {
    e.trivial_leaf_children().is_some_and(|c| !c.is_empty())
        && e.is_pure_arith_leaf()
        && !contains_refused_trap(e, overflow, policy)
}

fn contains_refused_trap(e: &HirExpr, overflow: OverflowTraps, policy: PlainOverflow) -> bool {
    match &e.kind {
        HirExprKind::ArithBinary(ab) => {
            let divides = matches!(ab.op, ArithOp::Div | ArithOp::Mod);
            if divides && !ab.division_cannot_trap() {
                return true;
            }
            if ab.can_trap_on_overflow_under(policy) && overflow == OverflowTraps::Refused {
                return true;
            }
        }
        // A negation traps on the minimum exactly where its overflow verdict says so.
        HirExprKind::Unary(u)
            if matches!(u.op, UnaryOp::Neg)
                && e.ty.is_integer()
                && u.exactness.can_trap_under(policy) =>
        {
            return true;
        }
        _ => {}
    }
    e.trivial_leaf_children()
        .into_iter()
        .flatten()
        .any(|child| contains_refused_trap(child, overflow, policy))
}

/// `true` when `e` only reads memory and computes something — the wider
/// surface a *load* hoist needs. `obj.scale` (a field read over a valid
/// receiver) and `x as f64` (a cast) qualify, as do arithmetic trees built
/// from them.
///
/// An `Index` (`arr[k]`) or a `Deref` (`*p`) does **not** qualify: both can
/// trap on an invalid address — a bounds-check abort, or a null / dangling
/// raw-pointer read — and a hoist places the load unconditionally *before*
/// the loop. Ahead of a possibly-zero-trip loop, or past a leading
/// `break` / `return` / `throw` the body may take before ever reaching the
/// load, speculating a trapping load turns a clean run into an abort (or a
/// segfault for `Deref`). This is the load counterpart of the `Div` / `Mod`
/// exclusion [`is_hoistable_init`] already applies.
///
/// This says nothing about whether the loop *writes* the memory `e` reads;
/// [`body_writes_memory`] answers that, and the caller must consult it.
pub(super) fn is_hoistable_load(e: &HirExpr) -> bool {
    e.is_read_only_expr()
        && computes_something(e)
        && !contains_refused_trap(e, OverflowTraps::Refused, ArithOverflow::PLAIN_OPERATOR)
        && !contains_trapping_load(e)
}

/// `true` when the loop body can write memory that a hoisted load — or a
/// hoisted pure call — might read or be reordered around.
///
/// `record_binding_write` — the analysis behind `LoopDeps` — deliberately
/// ignores writes *through* a binding: `obj.f = …`, `arr[i] = …`, `*p = …`
/// never enter `mutated_locals`. So a load hoist cannot lean on it. This
/// is the sub-approximation that replaces the alias analysis Axle does not
/// have: refuse the hoist whenever the body holds a store to a place, a
/// call that is not itself [`is_pure_call`] (an opaque call may write
/// through any pointer it was handed), an `&x` whose address may be
/// written through, an allocation (whose constructor runs arbitrary
/// code), or a statement-level write the expression walk cannot see — a bulk
/// `ArrayCopy` / `ArrayFill` / `ArrayMove`, a release, a `super(..)` call. A
/// call already proven pure is not itself a write — otherwise no body
/// containing the very call under consideration could ever hoist it.
///
/// The classification is [`write_effects`](crate::hir_passes::write_effects),
/// shared with CSE. Coarse on purpose: the cost of a false `true` is a missed
/// hoist; the cost of a false `false` is reading a stale value.
pub(super) fn body_writes_memory(body: &HirBlock, facts: HoistFacts) -> bool {
    let call_is_quiet = |call: &HirExpr| is_pure_call(call, facts);
    MemoryWriteFinder::searching(&call_is_quiet, AddressOf::CountsAsWrite).in_block(body)
}

/// `true` when a standalone expression can write memory a hoisted load
/// might read — the per-expression sibling of [`body_writes_memory`],
/// sharing its classification. Used for a C-style `for`'s `update`
/// slot, which sits outside `body.stmts` yet may store through a place or
/// call before the next iteration.
pub(super) fn expr_writes_memory(expr: &HirExpr, facts: HoistFacts) -> bool {
    let call_is_quiet = |call: &HirExpr| is_pure_call(call, facts);
    MemoryWriteFinder::searching(&call_is_quiet, AddressOf::CountsAsWrite).in_expr(expr)
}

/// `true` when every `Local` / `Param` leaf of `e` is defined outside the
/// loop — none is reassigned, address-taken, declared in the body, or the
/// induction (all gathered in `deps`). Such an `e` evaluates to the same
/// value every iteration.
pub(super) fn operands_all_external(e: &HirExpr, deps: &LoopDeps) -> bool {
    let mut chk = ExternalCheck { deps, ok: true };
    chk.visit_expr(e);
    chk.ok
}

struct ExternalCheck<'a> {
    deps: &'a LoopDeps,
    ok: bool,
}

impl HirVisit for ExternalCheck<'_> {
    fn visit_expr(&mut self, expr: &HirExpr) {
        match &expr.kind {
            HirExprKind::Local(l)
                if self.deps.mutated_locals.contains(l) || self.deps.body_decls.contains(l) =>
            {
                self.ok = false;
            }
            HirExprKind::Param(p) if self.deps.mutated_params.contains(p) => {
                self.ok = false;
            }
            _ => {}
        }
        walk_hir_expr(self, expr);
    }
}

/// The whole-program purity / may-throw / may-trap facts a `Call` hoist needs,
/// bundled since they travel together from [`super::run`] into every
/// loop-kind hoist helper (CONV-014). `Copy` — three shared references,
/// cheap to pass by value down the hoist call chain.
#[derive(Clone, Copy)]
pub(super) struct HoistFacts<'a> {
    pub purity: &'a HashMap<FunctionId, PurityInfo>,
    pub may_throw: &'a HashSet<FunctionId>,
    /// The callees whose body may abort the program
    /// ([`super::trap::functions_that_may_trap`]).
    pub may_trap: &'a HashSet<FunctionId>,
}

/// The callee of `e` when `e` is a `Call` to a top-level function proven pure —
/// no observable memory effect at all (`MemoryEffect::None`, the same
/// verdict that earns codegen's `memory(none)` attribute) — and proven
/// never to propagate an exception. Both facts come from the snapshot
/// [`super::run`] takes of the canonical `hir_analyses::purity` /
/// `may_throw` passes; a callee missing from `facts.purity` (not
/// classified pure) fails conservatively, exactly like one present in
/// `facts.may_throw` — the worst case is a missed hoist, never a moved
/// side effect or a swallowed exception.
fn pure_callee(e: &HirExpr, facts: HoistFacts) -> Option<FunctionId> {
    let HirExprKind::Call(call) = &e.kind else {
        return None;
    };
    let fid = call.target.referenceable_function_id()?;
    let is_pure = facts
        .purity
        .get(&fid)
        .is_some_and(|p| p.memory_effect == MemoryEffect::None);
    match is_pure && !facts.may_throw.contains(&fid) {
        true => Some(fid),
        false => None,
    }
}

/// `true` when `e` is a call that writes no memory and lets no exception out —
/// what the write scan needs to count the call as quiet. A pure callee that may
/// abort is still quiet: whether it may *move* is [`is_hoistable_call`]'s question.
pub(super) fn is_pure_call(e: &HirExpr, facts: HoistFacts) -> bool {
    pure_callee(e, facts).is_some()
}

/// `true` when `e` is a [`is_pure_call`] that may also leave the loop. A callee
/// whose body may abort (a division the stamps do not clear, an unproven
/// overflow, an opaque call) leaves only where `traps` says the abort would have
/// fired first anyway — the same first-iteration rule an arithmetic trap
/// follows. The call's arguments are checked for loop invariance by the caller
/// via [`operands_all_external`], which already descends into a `Call`'s
/// `args`; this predicate judges only the callee itself.
pub(super) fn is_hoistable_call(e: &HirExpr, facts: HoistFacts, traps: OverflowTraps) -> bool {
    let Some(fid) = pure_callee(e, facts) else {
        return false;
    };
    match (facts.may_trap.contains(&fid), traps) {
        (true, OverflowTraps::Refused) => false,
        (true, OverflowTraps::Carried) | (false, _) => true,
    }
}

/// Extract a loop-invariant pure-arithmetic sub-expression buried inside
/// a larger, still-variant term of a *kept* top-level statement — the
/// wider-tree sibling of the whole-`let` hoist [`is_hoistable_init`]
/// already performs. `let y = w*h + i;`, with `i` the induction, leaves
/// behind a fresh preheader `let _licm = w*h;` and rewrites the kept
/// statement to `let y = _licm + i;` — `w*h` is computed once, `i`'s
/// contribution is still added every iteration.
///
/// The search never leaves the trivial-leaf family
/// ([`HirExpr::trivial_leaf_children_mut`]) [`is_hoistable_init`] is
/// itself built on: a `Call` / `Field` / `Index` / `Match` boundary is
/// never crossed, so a pattern-bound or nested-loop-scoped local hidden
/// past that boundary can never be mistaken for an outside-the-loop
/// operand. Only `VariableDecl` / `Expression` top-level statements are
/// scanned — the same top-level-only scope the whole-`let` hoist keeps —
/// and each statement's own top-level value is never itself a
/// candidate (that is the whole-`let` hoist's job); only a genuine
/// proper sub-term qualifies.
pub(super) struct SubexprExtractor<'a> {
    /// The loop's variant sets: a node reading any of them is not hoistable.
    pub(super) deps: &'a LoopDeps,
    /// Mints the `_licm` temporaries.
    pub(super) minter: &'a mut LocalMinter,
    /// Mints the replacement `Local` reads.
    pub(super) ids: &'a mut NodeIdAllocator,
}

impl SubexprExtractor<'_> {
    /// The pre-header `let`s for every hoistable sub-term of `body`'s top-level
    /// statements, in source order.
    pub(super) fn extract_from(&mut self, body: &mut HirBlock) -> Vec<HirStmt> {
        let mut hoisted = Vec::new();
        for stmt in &mut body.stmts {
            self.hoist_from_stmt(stmt, &mut hoisted);
        }
        hoisted
    }

    fn hoist_from_stmt(&mut self, stmt: &mut HirStmt, hoisted: &mut Vec<HirStmt>) {
        match &mut stmt.kind {
            HirStmtKind::VariableDecl(vd) => {
                if let Some(init) = &mut vd.init {
                    self.hoist_from_children(init, hoisted);
                }
            }
            HirStmtKind::Expression(e) => self.hoist_from_children(e, hoisted),
            _ => {}
        }
    }

    /// Search strictly *below* `expr` — `expr` is the statement's own
    /// top-level value, already judged (accepted or rejected) by the
    /// whole-`let` hoist, so it is never re-considered here; only a proper
    /// descendant can be extracted.
    fn hoist_from_children(&mut self, expr: &mut HirExpr, hoisted: &mut Vec<HirStmt>) {
        if let Some(children) = expr.trivial_leaf_children_mut() {
            for child in children {
                self.hoist_from_expr(child, hoisted);
            }
        }
    }

    /// Depth-first search for the maximal hoistable sub-tree: a node
    /// qualifying under [`is_hoistable_init`] + [`operands_all_external`] is
    /// extracted whole (its own children are never separately reconsidered);
    /// otherwise the search continues into its `trivial_leaf_children_mut` —
    /// the same family boundary `is_hoistable_init` is built on.
    fn hoist_from_expr(&mut self, expr: &mut HirExpr, hoisted: &mut Vec<HirStmt>) {
        if is_hoistable_init(expr) && operands_all_external(expr, self.deps) {
            self.hoist_in_place(expr, hoisted);
            return;
        }
        self.hoist_from_children(expr, hoisted);
    }

    /// Replace `expr` in place with a read of a freshly minted temporary,
    /// pushing `let _licm = <original expr>;` onto `hoisted`. The moved
    /// subtree keeps its own `HirNodeId`s (no clone, no duplication); only
    /// the replacement `Local` read is a genuinely new node, minted from
    /// `ids` exactly as every other post-lowering rewrite mints one.
    fn hoist_in_place(&mut self, expr: &mut HirExpr, hoisted: &mut Vec<HirStmt>) {
        let span = expr.span;
        let ty = expr.ty.clone();
        let local = self.minter.fresh(|_| "_licm".to_string(), ty.clone(), span);
        let init = mem::replace(
            expr,
            HirExpr::new(
                self.ids.fresh(),
                span,
                ty.clone(),
                HirExprKind::Local(local),
            ),
        );
        hoisted.push(HirStmt::new(
            HirStmtKind::VariableDecl(HirVariableDecl {
                local,
                name: "_licm".to_string(),
                ty,
                init: Some(init),
                mutability: Mutability::Mutable,
            }),
            span,
        ));
    }
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir_core::ids::{HirNodeId, TypeId};
    use axle_hir_core::stamp::{PassId, Reason, Stamped};
    use axle_hir_core::ty::{HirType, ScalarSignedness};
    use axle_hir_core::verdict::{
        AccessBytes, ArithFit, ArithOverflow, BoundsCheckPolicy, HirLenSource, IndexSignedness,
        LoadAbiAttrs, OverflowSafety,
    };

    use axle_hir::expr::{HirArithBinary, HirLValue};

    use super::*;

    /// An empty purity / may-throw snapshot — every `Call` in these
    /// fixtures is therefore judged opaque (not proven pure), matching
    /// the pre-`hir_analyses::purity` default a real compile would see
    /// for an unclassified callee.
    fn no_facts() -> (HashMap<FunctionId, PurityInfo>, HashSet<FunctionId>) {
        (HashMap::new(), HashSet::new())
    }

    fn local(id: u32) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            Span::new(0, 1),
            HirType::I32,
            HirExprKind::Local(LocalId::new(id)),
        )
    }

    fn arith(op: ArithOp, lhs: HirExpr, rhs: HirExpr) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            Span::new(0, 1),
            HirType::I32,
            HirExprKind::ArithBinary(HirArithBinary {
                div: Default::default(),
                signedness: ScalarSignedness::default(),
                op,
                lhs: Box::new(lhs),
                rhs: Box::new(rhs),
                unified_ty: HirType::I32,
                exactness: Default::default(),
            }),
        )
    }

    /// `arith`, under the overflow verdict the test is about.
    fn arith_under(safety: OverflowSafety, op: ArithOp, lhs: HirExpr, rhs: HirExpr) -> HirExpr {
        let mut e = arith(op, lhs, rhs);
        if let HirExprKind::ArithBinary(b) = &mut e.kind {
            b.exactness = safety;
        }
        e
    }

    fn proven_to_fit() -> OverflowSafety {
        let mut safety = OverflowSafety::default();
        safety.set_fit(Stamped::new(
            ArithFit::Proven,
            PassId::ArithFit,
            Reason::OperandsFitTheWindow,
        ));
        safety
    }

    #[test]
    fn test_is_hoistable_init_accepts_wrapping_mul() {
        let product = arith_under(
            OverflowSafety::of(ArithOverflow::Wrapping),
            ArithOp::Mul,
            local(0),
            local(1),
        );
        assert!(is_hoistable_init(&product));
    }

    #[test]
    fn test_is_hoistable_init_accepts_a_mul_proven_to_fit() {
        let product = arith_under(proven_to_fit(), ArithOp::Mul, local(0), local(1));
        assert!(is_hoistable_init(&product));
    }

    /// An exact product no analysis bounded aborts on overflow: moving it ahead
    /// of a loop that may run zero times would raise that abort for a program
    /// that never evaluated it.
    #[test]
    fn test_is_hoistable_init_refuses_an_unproven_exact_mul_under_a_trapping_policy() {
        let product = arith(ArithOp::Mul, local(0), local(1));
        assert!(!hoistable_init_under(
            &product,
            OverflowTraps::Refused,
            PlainOverflow::Traps
        ));
    }

    /// Under the policy where the plain operator wraps, an unproven exact
    /// product has no overflow trap, so it hoists like any pure arithmetic.
    #[test]
    fn test_is_hoistable_init_accepts_an_unproven_exact_mul_under_a_wrapping_policy() {
        let product = arith(ArithOp::Mul, local(0), local(1));
        assert!(hoistable_init_under(
            &product,
            OverflowTraps::Refused,
            PlainOverflow::Wraps
        ));
    }

    /// The public entry point asks the language's own policy.
    #[test]
    fn test_is_hoistable_init_entry_point_follows_the_plain_operator_policy() {
        let product = arith(ArithOp::Mul, local(0), local(1));
        assert_eq!(
            is_hoistable_init(&product),
            ArithOverflow::PLAIN_OPERATOR == PlainOverflow::Wraps
        );
    }

    /// Whatever the overflow policy, a division that can trap stays refused for
    /// a hoist certain to run first, and the same product is accepted.
    #[test]
    fn test_is_hoistable_trapping_init_carries_only_the_overflow_trap() {
        assert!(is_hoistable_trapping_init(&arith(
            ArithOp::Mul,
            local(0),
            local(1)
        )));
        assert!(!is_hoistable_trapping_init(&arith(
            ArithOp::Div,
            local(0),
            local(1)
        )));
    }

    #[test]
    fn test_is_hoistable_init_rejects_bare_leaf() {
        assert!(!is_hoistable_init(&local(0)));
    }

    #[test]
    fn test_is_hoistable_init_rejects_div_mod() {
        assert!(!is_hoistable_init(&arith(ArithOp::Div, local(0), local(1))));
        assert!(!is_hoistable_init(&arith(ArithOp::Mod, local(0), local(1))));
        // ...even when the trap op is nested under a safe one.
        let nested = arith(
            ArithOp::Add,
            local(0),
            arith(ArithOp::Div, local(1), local(2)),
        );
        assert!(!is_hoistable_init(&nested));
    }

    fn lit(v: i128) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            Span::new(0, 1),
            HirType::I32,
            HirExprKind::IntLiteral(v),
        )
    }

    /// A literal divisor outside `{0, -1}` makes the division total, so
    /// hoisting it cannot move a trap.
    #[test]
    fn test_is_hoistable_init_accepts_literal_divisor() {
        assert!(is_hoistable_init(&arith(ArithOp::Div, local(0), lit(8))));
        assert!(is_hoistable_init(&arith(ArithOp::Mod, local(0), lit(256))));
        assert!(is_hoistable_init(&arith(ArithOp::Div, local(0), lit(-2))));
    }

    #[test]
    fn test_is_hoistable_init_rejects_zero_and_minus_one_divisors() {
        // Divide by zero aborts.
        assert!(!is_hoistable_init(&arith(ArithOp::Div, local(0), lit(0))));
        // `INT_MIN / -1` overflows the quotient — codegen guards it.
        assert!(!is_hoistable_init(&arith(ArithOp::Div, local(0), lit(-1))));
        assert!(!is_hoistable_init(&arith(ArithOp::Mod, local(0), lit(-1))));
    }

    fn float_lit(v: f64) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            Span::new(0, 1),
            HirType::F64,
            HirExprKind::FloatLiteral(v),
        )
    }

    fn float_arith(op: ArithOp, lhs: HirExpr, rhs: HirExpr) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            Span::new(0, 1),
            HirType::F64,
            HirExprKind::ArithBinary(HirArithBinary {
                div: Default::default(),
                signedness: ScalarSignedness::default(),
                op,
                lhs: Box::new(lhs),
                rhs: Box::new(rhs),
                unified_ty: HirType::F64,
                exactness: Default::default(),
            }),
        )
    }

    /// A float division follows IEEE-754 and cannot trap, so it hoists whatever
    /// its divisor is: a float literal, zero included, an integer literal zero
    /// converted to the float type, or a value known only at run time.
    #[test]
    fn test_is_hoistable_init_float_divisor_hoists_whatever_it_is() {
        let div = |d: HirExpr| float_arith(ArithOp::Div, local(0), d);
        assert!(is_hoistable_init(&div(float_lit(2.0))));
        assert!(is_hoistable_init(&div(float_lit(0.0))));
        assert!(is_hoistable_init(&div(float_lit(-0.0))));
        assert!(is_hoistable_init(&div(lit(0))));
        assert!(is_hoistable_init(&div(local(1))));
        assert!(is_hoistable_init(&float_arith(
            ArithOp::Mod,
            local(0),
            local(1)
        )));
    }

    /// The same shape over integers keeps the conservative rejection: only the
    /// float type lifts it.
    #[test]
    fn test_is_hoistable_init_integer_division_by_a_runtime_value_stays_behind() {
        assert!(!is_hoistable_init(&arith(ArithOp::Div, local(0), local(1))));
    }

    fn field(recv: HirExpr) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            Span::new(0, 1),
            HirType::I32,
            HirExprKind::Field(axle_hir::expr::HirFieldExpr {
                receiver: Box::new(recv),
                index: 0,
                origin: TypeId::new(1),
                load_attrs: LoadAbiAttrs::default(),
                bytes: AccessBytes::default(),
                receiver_storage: Default::default(),
            }),
        )
    }

    fn index(recv: HirExpr, idx: HirExpr) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            Span::new(0, 1),
            HirType::I32,
            HirExprKind::Index(axle_hir::expr::HirIndexExpr {
                receiver: Box::new(recv),
                idx: Box::new(idx),
                idx_signedness: IndexSignedness::default(),
                check: Stamped::conservative(BoundsCheckPolicy::Checked),
                len_source: HirLenSource::Unknown,
                bytes: AccessBytes::default(),
            }),
        )
    }

    fn deref(ptr: HirExpr) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            Span::new(0, 1),
            HirType::I32,
            HirExprKind::Deref(Box::new(ptr)),
        )
    }

    /// A field read over a valid receiver never traps, so it stays a
    /// hoistable load.
    #[test]
    fn test_is_hoistable_load_accepts_field_read() {
        assert!(is_hoistable_load(&field(local(0))));
    }

    /// `arr[k]` can abort on an out-of-bounds bounds check; hoisting it
    /// ahead of a possibly-zero-trip loop would speculate that abort.
    #[test]
    fn test_is_hoistable_load_rejects_index() {
        assert!(!is_hoistable_load(&index(local(0), local(1))));
    }

    /// `*p` can segfault on a null / dangling pointer — never speculate it.
    #[test]
    fn test_is_hoistable_load_rejects_deref() {
        assert!(!is_hoistable_load(&deref(local(0))));
    }

    /// A trapping `Index` buried under an otherwise-safe field access
    /// (`arr[k].scale`) is still caught by the recursive scan.
    #[test]
    fn test_is_hoistable_load_rejects_trapping_load_under_a_field() {
        assert!(!is_hoistable_load(&field(index(local(0), local(1)))));
    }

    #[test]
    fn test_operands_all_external_false_when_operand_mutated() {
        let mut deps = LoopDeps::default();
        deps.mutated_locals.insert(LocalId::new(1));
        let e = arith(ArithOp::Add, local(0), local(1));
        assert!(!operands_all_external(&e, &deps));
    }

    #[test]
    fn test_operands_all_external_false_when_operand_body_declared() {
        let mut deps = LoopDeps::default();
        deps.body_decls.insert(LocalId::new(0));
        let e = arith(ArithOp::Add, local(0), local(1));
        assert!(!operands_all_external(&e, &deps));
    }

    #[test]
    fn test_operands_all_external_true_for_outside_locals() {
        let deps = LoopDeps::default();
        let e = arith(ArithOp::Mul, local(7), local(8));
        assert!(operands_all_external(&e, &deps));
    }

    #[test]
    fn test_add_induction_identifier_marks_local_variant() {
        // A `for x of ..` induction `x` must land in the variant set, so an
        // init reading `x` is never treated as loop-invariant.
        let mut deps = LoopDeps::default();
        add_induction(&HirForPattern::Identifier(LocalId::new(4)), &mut deps);
        assert!(deps.mutated_locals.contains(&LocalId::new(4)));
        // An init built from the induction is therefore not external.
        let e = arith(ArithOp::Add, local(4), local(9));
        assert!(!operands_all_external(&e, &deps));
    }

    fn assign(id: u32, value: HirExpr) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            Span::new(0, 1),
            HirType::Unit,
            HirExprKind::Assign(axle_hir::expr::HirAssignExpr {
                target: HirLValue::Local(LocalId::new(id)),
                value: Box::new(value),
            }),
        )
    }

    #[test]
    fn test_add_expr_writes_records_reassigned_local() {
        // A `for` update `i = i + 1` reassigns `i`; folding it into the
        // deps marks `i` variant so an init reading it can't hoist.
        let mut deps = LoopDeps::default();
        add_expr_writes(
            &assign(4, arith(ArithOp::Add, local(4), local(9))),
            &mut deps,
        );
        assert!(deps.mutated_locals.contains(&LocalId::new(4)));
        let reads_i = arith(ArithOp::Mul, local(4), local(7));
        assert!(!operands_all_external(&reads_i, &deps));
    }

    #[test]
    fn test_expr_writes_memory_false_for_pure_update() {
        // `i = i + 1` writes only a local binding, no memory place.
        let (purity, may_throw) = no_facts();
        let may_trap = HashSet::new();
        let facts = HoistFacts {
            purity: &purity,
            may_throw: &may_throw,
            may_trap: &may_trap,
        };
        let update = assign(4, arith(ArithOp::Add, local(4), local(9)));
        assert!(!expr_writes_memory(&update, facts));
    }

    #[test]
    fn test_expr_writes_memory_true_for_store_through_place() {
        // `*p = v` stores through a place — a hoisted load could go stale.
        let (purity, may_throw) = no_facts();
        let may_trap = HashSet::new();
        let facts = HoistFacts {
            purity: &purity,
            may_throw: &may_throw,
            may_trap: &may_trap,
        };
        let store = HirExpr::new(
            HirNodeId::new(0),
            Span::new(0, 1),
            HirType::Unit,
            HirExprKind::Assign(axle_hir::expr::HirAssignExpr {
                target: HirLValue::Deref(Box::new(local(3))),
                value: Box::new(local(2)),
            }),
        );
        assert!(expr_writes_memory(&store, facts));
    }

    #[test]
    fn test_add_induction_destructure_marks_all_bound_locals() {
        // A `for (a, b) of ..` destructure binds two variant locals.
        let mut deps = LoopDeps::default();
        add_induction(
            &HirForPattern::Destructure(vec![LocalId::new(1), LocalId::new(2)]),
            &mut deps,
        );
        assert!(deps.mutated_locals.contains(&LocalId::new(1)));
        assert!(deps.mutated_locals.contains(&LocalId::new(2)));
        // An init reading either bound local is not external.
        let reads_b = arith(ArithOp::Mul, local(2), local(7));
        assert!(!operands_all_external(&reads_b, &deps));
    }
}

//! Scalar loop-invariant code motion (LICM).
//!
//! Entry: [`run`], every function of the program, in the post-check schedule.
//! Exit: a loop body's top-level `let` of a pure non-trapping value — a pure
//! non-throwing call, or a buried arithmetic sub-expression — lifted into a
//! pre-header before the loop, computed once instead of every iteration.
//!
//! ## What is hoistable
//!
//! A top-level `let x = e` is hoistable only when `x` is a **by-value scalar**
//! (a non-scalar value's drop is already scheduled by `drop_insertion`), `x` is
//! never reassigned, and every operand `e` reads is external
//! (`operands_all_external` — not reassigned, address-taken, body-declared, or
//! the induction).
//!
//! `e` must be one of three surfaces: non-trapping pure arithmetic
//! (`is_hoistable_init`, no `Div` / `Mod` whose divisor could be `0` / `-1`); a
//! read of memory (`is_hoistable_load`: a field read such as `obj.scale`, a
//! length read, a cast — never an `Index` or a `Deref`, which can trap if
//! speculated ahead of a zero-trip loop, and `contains_trapping_load` refuses a
//! subtree holding one anywhere), only when the whole body writes no memory
//! (`body_writes_memory`); or a call proven pure and non-throwing
//! (`is_hoistable_call`: `MemoryEffect::None` in the `purity` snapshot, absent
//! from `may_throw`), under that same veto — the call writes nothing, but the
//! body's writes could still matter to whatever depended on it running in
//! place.
//!
//! An exact `+ - *` no analysis proved to fit is a trap, so it is hoistable only
//! where the trap would have fired anyway: in the leading statements of a body
//! certain to run once (`first_iteration`: a `do-while`, or a `for-of` over a
//! literal non-empty range) with nothing observable before it. Everywhere else
//! the overflow check stays in the loop.
//!
//! A hoistable sub-expression buried in a still-variant term is extracted on
//! its own ([`SubexprExtractor`]), inside the `trivial_leaf_children_mut`
//! family only — it never crosses a `Call` / `Field` / `Index` / `Match`
//! boundary into a pattern-bound or nested-loop-scoped local it could mistake
//! for external.
//!
//! ## Loops, soundness, ids
//!
//! `for-of` and `while` go through `pull_invariants` (the `for-of` folds its
//! induction in via `add_induction`); `do-while` reuses that path with no
//! pattern.
//!
//! A C-style `for` goes through `pull_for_loop_invariants`, gated on
//! `init` declaring a fresh local — the counter `update` reassigns; `update`
//! lives outside `body.stmts`, so its writes (`add_expr_writes`) and memory
//! stores (`expr_writes_memory`) are folded in by hand, and a `for (; cond; )`
//! has no counter to exclude and is left untouched.
//!
//! [`addr_taken::collect`] is the whole-function aliasing floor, taken before
//! the body is borrowed mutably: once the loop writes memory, every
//! address-taken binding joins the variant set (`poison_address_taken`),
//! because a store through an escaped pointer can change it with no
//! reassignment the dependency scan would see, and Axle has no alias analysis
//! to say otherwise.
//!
//! [`run`] snapshots `HirProgram::purity` and the set of functions whose mask
//! lets something out itself, calling `hir_analyses::purity` / `may_throw`
//! directly, because `run_analyses` — the official phase-3 stamp — runs after
//! this transform; the snapshot never reaches codegen.
//!
//! A sub-expression temporary is minted through [`LocalMinter`], never
//! `max(locals) + 1`: a `for` / `for-of` induction is bound to a phi with no
//! backing `HirLocal`.
//!
//! Descent is [`walk_stmt_rewrite`], bottom-up, and a `let` always precedes its
//! uses, so one top-down sweep settles a whole chain.

mod first_iteration;
mod invariance;
mod load_hoist;

use std::collections::HashSet;
use std::mem;

use axle_diagnostics::Span;
use axle_hir_core::ids::FunctionId;

use axle_hir::program::{HirProgram, NodeIdAllocator};
use axle_hir::stmt::{HirBlock, HirForLoopStmt, HirForPattern, HirStmt, HirStmtKind};
use axle_hir::visitor::{walk_stmt_rewrite, HirStmtRewrite};

use axle_sema_facts::place::addr_taken::{self, AddressTaken};

use crate::hir_analyses::{may_throw, purity};
use crate::hir_passes::LocalMinter;
use first_iteration::{FirstIterationPrefix, LoopEntry};
use invariance::{HoistFacts, LoopDeps, OverflowTraps, SubexprExtractor};

/// Hoist loop-invariant scalar `let`s, pure non-throwing calls, and
/// buried invariant sub-expressions out of every function's loops.
pub(in crate::hir_passes) fn run(program: &mut HirProgram) {
    // `purity` / `may_throw` are official phase-3 stamps (`run_analyses`, which
    // runs after this transform); LICM needs a call's verdict now, so it takes
    // its own snapshot via the same canonical analyses. `run_analyses`
    // recomputes both on the final HIR, superseding this snapshot for every
    // downstream reader.
    purity::run(program);
    may_throw::compute(program);
    let purity = program.purity.clone();
    let may_throw: HashSet<FunctionId> = program
        .functions
        .iter()
        .filter(|f| f.may_throw())
        .map(|f| f.id)
        .collect();
    let mut ids = program.take_node_id_allocator();
    for f in program.iter_user_functions_mut() {
        // Whole-function aliasing floor: a binding whose address escapes the
        // loop can be mutated in place by a `*p = …` store the body's write
        // scan cannot attribute to it (`axle_sema_facts::place::addr_taken` module docs). Computed
        // over the whole body before the rewrite borrows it mutably.
        let addr_taken = addr_taken::collect(&f.body);
        let mut licm = Licm {
            facts: HoistFacts {
                purity: &purity,
                may_throw: &may_throw,
            },
            minter: LocalMinter::for_function(f),
            ids: &mut ids,
            addr_taken,
        };
        licm.rewrite_block(&mut f.body);
        licm.minter.commit_to(f);
    }
    program.restore_node_id_allocator(ids);
}

/// Per-function LICM carrier: the whole-program call facts (read-only,
/// `Copy`), the pass-temporary local minter for extracted sub-expression
/// temporaries, and the shared node-id allocator those temporaries'
/// replacement reads are minted from.
struct Licm<'a> {
    facts: HoistFacts<'a>,
    minter: LocalMinter,
    ids: &'a mut NodeIdAllocator,
    /// Bindings whose address is taken anywhere in the function. When the
    /// loop body writes memory, every one of these is folded into the
    /// variant set — a store through an escaped pointer may have changed it
    /// even with no syntactic reassignment (see [`axle_sema_facts::place::addr_taken`]).
    addr_taken: AddressTaken,
}

impl HirStmtRewrite for Licm<'_> {
    fn rewrite_stmt(&mut self, stmt: HirStmt, out: &mut Vec<HirStmt>) {
        // Rewrite nested structure first (inner loops hoist into their own
        // pre-header) via the central exhaustive walker, then examine the
        // rebuilt statement for hoisting.
        let mut rebuilt = Vec::new();
        walk_stmt_rewrite(self, stmt, &mut rebuilt);
        for s in rebuilt {
            self.hoist(s, out);
        }
    }
}

impl Licm<'_> {
    /// Pull invariant `let`s out of a loop body into the pre-header. The
    /// two **iterating** loops handled here carry an induction (`for-of`)
    /// or header slots (C-style `for`) that constrain invariance; the two
    /// **condition** loops (`while` / `do-while`) and every non-loop
    /// statement route on to [`Self::hoist_condition_loop`]. Descent is
    /// the walker's job, so any non-loop statement is left un-hoisted,
    /// never mis-descended.
    fn hoist(&mut self, stmt: HirStmt, out: &mut Vec<HirStmt>) {
        let span = stmt.span;
        match stmt.kind {
            HirStmtKind::ForOf(mut fo) => {
                let pattern = fo.pattern.clone();
                let entry = LoopEntry::of_for_of(&fo);
                let hoisted = self.pull_invariants(&mut fo.body, Some(&pattern), entry);
                out.extend(hoisted);
                out.push(HirStmt::new(HirStmtKind::ForOf(fo), span));
            }
            HirStmtKind::ForLoop(mut fl) => {
                let hoisted = self.pull_for_loop_invariants(&mut fl);
                out.extend(hoisted);
                out.push(HirStmt::new(HirStmtKind::ForLoop(fl), span));
            }
            other => self.hoist_condition_loop(other, span, out),
        }
    }

    /// Hoist out of a **condition loop** (`while` / `do-while`) — neither
    /// has an induction or header slots, so the whole-body `pull_invariants`
    /// with no pattern applies to both. A `do-while` body runs at least
    /// once, so it is the one condition loop that may carry a trap out ahead
    /// of itself ([`LoopEntry::AlwaysRuns`]). Any non-loop statement passes
    /// through unchanged.
    fn hoist_condition_loop(&mut self, kind: HirStmtKind, span: Span, out: &mut Vec<HirStmt>) {
        match kind {
            HirStmtKind::While(mut w) => {
                let hoisted = self.pull_invariants(&mut w.body, None, LoopEntry::MaybeSkipped);
                out.extend(hoisted);
                out.push(HirStmt::new(HirStmtKind::While(w), span));
            }
            HirStmtKind::DoWhile(mut dw) => {
                let hoisted = self.pull_invariants(&mut dw.body, None, LoopEntry::AlwaysRuns);
                out.extend(hoisted);
                out.push(HirStmt::new(HirStmtKind::DoWhile(dw), span));
            }
            other => out.push(HirStmt::new(other, span)),
        }
    }

    /// Remove and return the loop body's hoistable top-level `let`s /
    /// pure calls, leaving the rest of the body intact, then extract any
    /// hoistable sub-expression still buried in what's left.
    ///
    /// Statements are examined in program order, and a hoisted local
    /// leaves `body_decls` as it goes: once `let a = w*h` sits in the
    /// pre-header, `a` is defined outside the loop, so the following
    /// `let b = a*scale` is itself invariant. A `let` always precedes its
    /// uses, so one top-down sweep settles a whole chain — no fixpoint
    /// needed.
    ///
    /// `self.minter` / `self.ids` are only touched by the
    /// sub-expression extraction; the whole-statement hoist mints
    /// nothing (it moves an existing statement verbatim).
    fn pull_invariants(
        &mut self,
        body: &mut HirBlock,
        pattern: Option<&HirForPattern>,
        entry: LoopEntry,
    ) -> Vec<HirStmt> {
        let mut deps = invariance::collect(body);
        if let Some(p) = pattern {
            invariance::add_induction(p, &mut deps);
        }
        // Whether a load may leave the loop at all, decided once for the
        // whole body: if anything in it writes memory, no read of memory
        // is stable.
        let loads = if invariance::body_writes_memory(body, self.facts) {
            LoadHoisting::Refused
        } else {
            LoadHoisting::Allowed
        };
        // The same memory write can reach an address-taken scalar through an
        // escaped pointer, changing it with no syntactic reassignment the
        // dep scan would see. Fold those bindings into the variant set so a
        // pure-arithmetic init reading one is never hoisted stale.
        if loads == LoadHoisting::Refused {
            poison_address_taken(&mut deps, &self.addr_taken);
        }
        let rules = HoistRules {
            loads,
            facts: self.facts,
        };
        let mut hoisted = drain_hoistable(body, &mut deps, rules, entry);
        hoisted.extend(
            SubexprExtractor {
                deps: &deps,
                minter: &mut self.minter,
                ids: self.ids,
            }
            .extract_from(body),
        );
        hoisted
    }

    /// Pull invariant `let`s / pure calls out of a C-style
    /// `for (init; cond; update)`.
    ///
    /// Rewritten only when `init` **declares a fresh local** (returns
    /// nothing otherwise): that local is the induction counter `update`
    /// reassigns, so it is folded into the variant set exactly as a
    /// `for-of` pattern is, and a `for` with no such binding offers no
    /// counter to exclude.
    ///
    /// `update` lives outside `body.stmts`, so both its writes
    /// ([`invariance::add_expr_writes`]) and its potential memory stores
    /// ([`invariance::expr_writes_memory`]) are folded in by hand before the
    /// body is partitioned — [`invariance::collect`] never sees the header
    /// slots.
    fn pull_for_loop_invariants(&mut self, fl: &mut HirForLoopStmt) -> Vec<HirStmt> {
        let Some(init) = fl.init.as_deref() else {
            return Vec::new();
        };
        let HirStmtKind::VariableDecl(vd) = &init.kind else {
            return Vec::new();
        };
        let induction = vd.local;
        let mut deps = invariance::collect(&fl.body);

        // The counter changes every iteration; a value built from it is not
        // invariant, so it joins the variant set like a `for-of` induction.
        deps.mutated_locals.insert(induction);
        if let Some(update) = &fl.update {
            invariance::add_expr_writes(update, &mut deps);
        }

        // A load leaves the loop only if neither the body nor the `update`
        // writes memory it might read.
        let writes_memory = invariance::body_writes_memory(&fl.body, self.facts)
            || fl
                .update
                .as_ref()
                .is_some_and(|u| invariance::expr_writes_memory(u, self.facts));
        let loads = if writes_memory {
            LoadHoisting::Refused
        } else {
            LoadHoisting::Allowed
        };

        // A memory write (body or `update`) may reach an address-taken scalar
        // through an escaped pointer — fold those bindings into the variant
        // set so an init reading one is never hoisted stale.
        if loads == LoadHoisting::Refused {
            poison_address_taken(&mut deps, &self.addr_taken);
        }
        let rules = HoistRules {
            loads,
            facts: self.facts,
        };
        let mut hoisted = drain_hoistable(&mut fl.body, &mut deps, rules, LoopEntry::MaybeSkipped);
        hoisted.extend(
            SubexprExtractor {
                deps: &deps,
                minter: &mut self.minter,
                ids: self.ids,
            }
            .extract_from(&mut fl.body),
        );
        hoisted
    }
}

/// Fold every whole-function address-taken binding into `deps` as variant.
/// Called once the loop is known to write memory: a store through a pointer
/// that escaped an enclosing `&x` may then have changed `x` with no
/// reassignment the dep scan can see, so a pure-arithmetic init reading it
/// must not be hoisted stale (see [`axle_sema_facts::place::addr_taken`]).
fn poison_address_taken(deps: &mut LoopDeps, taken: &AddressTaken) {
    deps.mutated_locals.extend(taken.locals.iter().copied());
    deps.mutated_params.extend(taken.params.iter().copied());
}

/// Partition `body`'s top-level statements into the hoistable invariants
/// (returned, for the pre-header) and the residual (left in `body`).
///
/// A hoisted `let` leaves `body_decls` as it goes, so a following `let`
/// built on it becomes invariant in the same top-down sweep — a `let`
/// always precedes its uses, so one pass settles a whole chain.
///
/// `entry` decides whether an exact operation that may overflow can leave too:
/// only while the body is certain to run it first ([`FirstIterationPrefix`]).
fn drain_hoistable(
    body: &mut HirBlock,
    deps: &mut LoopDeps,
    rules: HoistRules,
    entry: LoopEntry,
) -> Vec<HirStmt> {
    let mut hoisted = Vec::new();
    let mut kept = Vec::with_capacity(body.stmts.len());
    let mut prefix = FirstIterationPrefix::at_entry(entry);
    for stmt in mem::take(&mut body.stmts) {
        if rules.admits(&stmt, deps, prefix.overflow_traps()) {
            if let HirStmtKind::VariableDecl(vd) = &stmt.kind {
                deps.body_decls.remove(&vd.local);
            }
            hoisted.push(stmt);
        } else {
            prefix.passed_over(&stmt);
            kept.push(stmt);
        }
    }
    body.stmts = kept;
    hoisted
}

/// Whether a read of memory may leave the loop, decided once over the whole
/// body: if anything in it writes memory, no read of memory is stable.
#[derive(Clone, Copy, PartialEq, Eq)]
enum LoadHoisting {
    /// The body writes no memory, so loads and pure calls are stable.
    Allowed,
    /// The body (or a `for` update) writes memory.
    Refused,
}

/// What a candidate `let` is judged against, besides the loop's own variants.
#[derive(Clone, Copy)]
struct HoistRules<'a> {
    loads: LoadHoisting,
    facts: HoistFacts<'a>,
}

impl HoistRules<'_> {
    /// A top-level `let x = e` whose local is a never-reassigned scalar and
    /// whose `e` is a loop-invariant non-trapping computation.
    ///
    /// `e` is a pure-arithmetic tree ([`invariance::is_hoistable_init`]),
    /// always; or — when [`LoadHoisting::Allowed`] — a read of memory
    /// ([`invariance::is_hoistable_load`]: `obj.scale`, `arr[k]`, `*p`, and
    /// arithmetic over them) or a call to a function proven pure and
    /// non-throwing ([`invariance::is_hoistable_call`]). The load gate is the
    /// whole of the anti-aliasing proof for both surfaces and doubles as the
    /// veto for a pure call: the call itself touches no memory, but the
    /// *caller*'s body might still write something the call's result would need
    /// to have observed had it stayed in place.
    ///
    /// `overflow` widens the arithmetic surface to an exact `+ - *` no analysis
    /// proved to fit, when the statement is certain to run first.
    fn admits(&self, stmt: &HirStmt, deps: &LoopDeps, overflow: OverflowTraps) -> bool {
        let HirStmtKind::VariableDecl(vd) = &stmt.kind else {
            return false;
        };
        let Some(init) = &vd.init else {
            return false;
        };
        let loads_allowed = self.loads == LoadHoisting::Allowed;
        let arithmetic = match overflow {
            OverflowTraps::Refused => invariance::is_hoistable_init(init),
            OverflowTraps::Carried => invariance::is_hoistable_trapping_init(init),
        };
        let computable = arithmetic
            || (loads_allowed && invariance::is_hoistable_load(init))
            || (loads_allowed && invariance::is_hoistable_call(init, self.facts));
        vd.ty.is_by_value_scalar()
            && !deps.mutated_locals.contains(&vd.local)
            && computable
            && invariance::operands_all_external(init, deps)
    }
}

#[cfg(test)]
mod tests {
    use std::collections::{HashMap, HashSet};

    use axle_common::Mutability;
    use axle_diagnostics::Span;
    use axle_hir_core::ids::{FunctionId, HirNodeId, LocalId, TypeId};
    use axle_hir_core::ops::ArithOp;
    use axle_hir_core::stamp::Stamped;
    use axle_hir_core::ty::{ArraySize, HirType, ScalarSignedness};
    use axle_hir_core::verdict::{
        AccessBytes, ArithOverflow, BoundsCheckPolicy, HirLenSource, IndexSignedness, LoadAbiAttrs,
        MemoryEffect, OverflowSafety, PurityInfo,
    };

    use axle_hir::expr::{
        HirArithBinary, HirAssignExpr, HirCallTarget, HirExpr, HirExprKind, HirLValue,
    };
    use axle_hir::stmt::{HirVariableDecl, HirWhileStmt};

    use super::*;

    fn local(id: u32) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            Span::new(0, 1),
            HirType::I32,
            HirExprKind::Local(LocalId::new(id)),
        )
    }

    fn product(a: HirExpr, b: HirExpr, safety: OverflowSafety) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            Span::new(0, 1),
            HirType::I32,
            HirExprKind::ArithBinary(HirArithBinary {
                div: Default::default(),
                signedness: ScalarSignedness::default(),
                op: ArithOp::Mul,
                lhs: Box::new(a),
                rhs: Box::new(b),
                unified_ty: HirType::I32,
                exactness: safety,
            }),
        )
    }

    /// A product that cannot trap: the tests that use it are about where a
    /// computation may move, not about what its overflow means.
    fn mul(a: HirExpr, b: HirExpr) -> HirExpr {
        product(a, b, OverflowSafety::of(ArithOverflow::Wrapping))
    }

    /// The plain `*` operator no analysis bounded: it aborts on overflow.
    fn exact_mul(a: HirExpr, b: HirExpr) -> HirExpr {
        product(a, b, OverflowSafety::default())
    }

    fn let_stmt(id: u32, init: HirExpr) -> HirStmt {
        HirStmt::new(
            HirStmtKind::VariableDecl(HirVariableDecl {
                local: LocalId::new(id),
                name: format!("v{id}"),
                ty: HirType::I32,
                init: Some(init),
                mutability: Mutability::Mutable,
            }),
            Span::new(0, 1),
        )
    }

    fn assign_stmt(id: u32, value: HirExpr) -> HirStmt {
        let e = HirExpr::new(
            HirNodeId::new(0),
            Span::new(0, 1),
            HirType::Unit,
            HirExprKind::Assign(HirAssignExpr {
                target: HirLValue::Local(LocalId::new(id)),
                value: Box::new(value),
            }),
        );
        HirStmt::new(HirStmtKind::Expression(e), Span::new(0, 1))
    }

    fn while_loop(body: Vec<HirStmt>) -> HirStmt {
        HirStmt::new(
            HirStmtKind::While(HirWhileStmt {
                condition: local(99),
                body: HirBlock::new(body, Span::new(0, 1)),
                bounds_prechecks: Vec::new(),
                meta: Default::default(),
            }),
            Span::new(0, 1),
        )
    }

    fn for_of_loop(pattern: HirForPattern, body: Vec<HirStmt>) -> HirStmt {
        for_of_range(int_lit(0), local(50), pattern, body)
    }

    /// A `for-of` over the half-open range `lo..hi`.
    fn for_of_range(
        lo: HirExpr,
        hi: HirExpr,
        pattern: HirForPattern,
        body: Vec<HirStmt>,
    ) -> HirStmt {
        use axle_hir_core::verdict::RangeSignedness;

        use axle_hir::expr::HirRangeBinary;
        use axle_hir::stmt::HirForOfStmt;
        let range = HirExpr::new(
            HirNodeId::new(0),
            Span::new(0, 1),
            HirType::I32,
            HirExprKind::RangeBinary(HirRangeBinary {
                inclusive: false,
                lo: Box::new(lo),
                hi: Box::new(hi),
                signedness: RangeSignedness::default(),
            }),
        );
        HirStmt::new(
            HirStmtKind::ForOf(HirForOfStmt {
                pattern,
                iterable: range,
                body: HirBlock::new(body, Span::new(0, 1)),
                bounds_prechecks: Vec::new(),
                has_outer_continue: false,
                meta: Default::default(),
            }),
            Span::new(0, 1),
        )
    }

    /// A `let v<id> : ty = init;` with a caller-chosen type — lets a test
    /// declare a non-scalar local whose init is otherwise hoistable.
    fn let_stmt_typed(id: u32, ty: HirType, init: HirExpr) -> HirStmt {
        HirStmt::new(
            HirStmtKind::VariableDecl(HirVariableDecl {
                local: LocalId::new(id),
                name: format!("v{id}"),
                ty,
                init: Some(init),
                mutability: Mutability::Mutable,
            }),
            Span::new(0, 1),
        )
    }

    fn run_block(stmts: Vec<HirStmt>) -> Vec<HirStmt> {
        let purity = HashMap::new();
        let may_throw = HashSet::new();
        run_block_with_facts(stmts, &purity, &may_throw)
    }

    /// [`run_block`] with a caller-supplied purity / may-throw snapshot —
    /// the pure, non-throwing call-hoisting tests need a `FunctionId` stamped
    /// pure / non-throwing (or deliberately not).
    fn run_block_with_facts(
        stmts: Vec<HirStmt>,
        purity: &HashMap<FunctionId, PurityInfo>,
        may_throw: &HashSet<FunctionId>,
    ) -> Vec<HirStmt> {
        run_block_with_facts_and_addr(stmts, purity, may_throw, Default::default())
    }

    /// [`run_block_with_facts`] with a caller-supplied whole-function
    /// address-taken set — the aliasing-floor tests need a binding marked
    /// address-taken in an enclosing scope the scanned block never shows.
    fn run_block_with_facts_and_addr(
        stmts: Vec<HirStmt>,
        purity: &HashMap<FunctionId, PurityInfo>,
        may_throw: &HashSet<FunctionId>,
        addr_taken: AddressTaken,
    ) -> Vec<HirStmt> {
        let mut ids = NodeIdAllocator::new(1000);
        let mut licm = Licm {
            facts: HoistFacts { purity, may_throw },
            minter: LocalMinter::from_seed(1000),
            ids: &mut ids,
            addr_taken,
        };
        let mut block = HirBlock::new(stmts, Span::new(0, 1));
        licm.rewrite_block(&mut block);
        block.stmts
    }

    fn do_while_loop(body: Vec<HirStmt>) -> HirStmt {
        HirStmt::new(
            HirStmtKind::DoWhile(axle_hir::stmt::HirDoWhileStmt {
                body: HirBlock::new(body, Span::new(0, 1)),
                condition: local(99),
                meta: Default::default(),
            }),
            Span::new(0, 1),
        )
    }

    /// A C-style `for (init; cond; update) { body }`. `init` is a fresh
    /// `let` (satisfying the fresh-local guard) or `None` (no counter).
    fn for_loop(init: Option<HirStmt>, update: Option<HirExpr>, body: Vec<HirStmt>) -> HirStmt {
        HirStmt::new(
            HirStmtKind::ForLoop(HirForLoopStmt {
                init: init.map(Box::new),
                condition: Some(local(99)),
                update,
                body: HirBlock::new(body, Span::new(0, 1)),
                meta: Default::default(),
                bounds_prechecks: Vec::new(),
            }),
            Span::new(0, 1),
        )
    }

    fn assign_expr(id: u32, value: HirExpr) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            Span::new(0, 1),
            HirType::Unit,
            HirExprKind::Assign(HirAssignExpr {
                target: HirLValue::Local(LocalId::new(id)),
                value: Box::new(value),
            }),
        )
    }

    fn deref_store(ptr_local: u32, value: HirExpr) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            Span::new(0, 1),
            HirType::Unit,
            HirExprKind::Assign(HirAssignExpr {
                target: HirLValue::Deref(Box::new(local(ptr_local))),
                value: Box::new(value),
            }),
        )
    }

    #[test]
    fn test_invariant_let_is_hoisted_before_loop() {
        // while (..) { let x = a(0) * b(1); }  →  let x = a*b; while (..) { }
        let out = run_block(vec![while_loop(vec![let_stmt(5, mul(local(0), local(1)))])]);
        assert_eq!(out.len(), 2, "hoisted let + while, got {out:#?}");
        assert!(matches!(out[0].kind, HirStmtKind::VariableDecl(_)));
        assert!(matches!(out[1].kind, HirStmtKind::While(_)));
        // The loop body is now empty.
        let HirStmtKind::While(w) = &out[1].kind else {
            panic!("expected while");
        };
        assert!(w.body.stmts.is_empty());
    }

    /// `let a = w*h; let b = a*s;` — once `a` is in the pre-header it is
    /// defined outside the loop, so `b` becomes invariant too and the
    /// whole chain lifts in one top-down sweep.
    #[test]
    fn test_invariant_chain_is_hoisted_whole() {
        let out = run_block(vec![while_loop(vec![
            let_stmt(5, mul(local(0), local(1))),
            let_stmt(6, mul(local(5), local(2))),
        ])]);
        assert_eq!(out.len(), 3, "two hoisted lets + while, got {out:#?}");
        assert!(matches!(out[0].kind, HirStmtKind::VariableDecl(_)));
        assert!(matches!(out[1].kind, HirStmtKind::VariableDecl(_)));
        let HirStmtKind::While(w) = &out[2].kind else {
            panic!("expected while");
        };
        assert!(w.body.stmts.is_empty(), "both lets left the body");
    }

    /// The chain stops where invariance stops: a link whose own local is
    /// reassigned in the body stays, and so does everything built on it.
    #[test]
    fn test_invariant_chain_stops_at_a_reassigned_link() {
        let out = run_block(vec![while_loop(vec![
            let_stmt(5, mul(local(0), local(1))),
            let_stmt(6, mul(local(5), local(2))),
            assign_stmt(5, local(0)),
        ])]);
        assert_eq!(out.len(), 1, "nothing hoisted, got {out:#?}");
    }

    // ── an exact product may trap: it moves only to where it ran first ──

    /// `while (..) { let x = a * b; }` — the loop may run zero times, so
    /// hoisting the exact product would raise an overflow abort for a program
    /// that never evaluated it. The check stays with the loop.
    #[test]
    #[ignore = "guards PlainOverflow::Traps; the plain operator wraps"]
    fn test_unproven_exact_product_stays_in_a_loop_that_may_run_zero_times() {
        let out = run_block(vec![while_loop(vec![let_stmt(
            5,
            exact_mul(local(0), local(1)),
        )])]);
        assert_eq!(out.len(), 1, "the product stays, got {out:#?}");
    }

    /// The same product in a `do-while`, whose body runs before any test: the
    /// trap fires at the same point of the run, once, so it may leave.
    #[test]
    fn test_unproven_exact_product_is_hoisted_before_a_do_while() {
        let out = run_block(vec![do_while_loop(vec![let_stmt(
            5,
            exact_mul(local(0), local(1)),
        )])]);
        assert_eq!(out.len(), 2, "hoisted product + do-while, got {out:#?}");
        assert!(matches!(out[0].kind, HirStmtKind::VariableDecl(_)));
    }

    /// An effect ahead of the product in the body would run after the hoisted
    /// trap instead of before it: the product stays.
    #[test]
    #[ignore = "guards PlainOverflow::Traps; the plain operator wraps"]
    fn test_unproven_exact_product_stays_behind_an_effect_in_a_do_while() {
        let out = run_block(vec![do_while_loop(vec![
            expr_stmt(call_fn(9, Vec::new())),
            let_stmt(5, exact_mul(local(0), local(1))),
        ])]);
        assert_eq!(out.len(), 1, "the call runs first, got {out:#?}");
    }

    /// A statement left behind that has no effect of its own does not stand in
    /// the way: the product still runs first.
    #[test]
    fn test_unproven_exact_product_hoists_past_an_inert_let_in_a_do_while() {
        let out = run_block(vec![do_while_loop(vec![
            let_stmt(6, add(local(2), local(3))),
            let_stmt(5, exact_mul(local(0), local(1))),
            assign_stmt(2, local(3)),
        ])]);
        assert_eq!(out.len(), 2, "hoisted product + do-while, got {out:#?}");
        let HirStmtKind::DoWhile(dw) = &out[1].kind else {
            panic!("expected do-while");
        };
        assert_eq!(dw.body.stmts.len(), 2, "the variant let and the write stay");
    }

    #[test]
    fn test_unproven_exact_product_is_hoisted_before_a_for_of_over_a_non_empty_range() {
        let out = run_block(vec![for_of_range(
            int_lit(0),
            int_lit(8),
            HirForPattern::Identifier(LocalId::new(7)),
            vec![let_stmt(5, exact_mul(local(0), local(1)))],
        )]);
        assert_eq!(out.len(), 2, "hoisted product + for-of, got {out:#?}");
        assert!(matches!(out[0].kind, HirStmtKind::VariableDecl(_)));
    }

    #[test]
    #[ignore = "guards PlainOverflow::Traps; the plain operator wraps"]
    fn test_unproven_exact_product_stays_in_a_for_of_with_a_runtime_bound() {
        let out = run_block(vec![for_of_loop(
            HirForPattern::Identifier(LocalId::new(7)),
            vec![let_stmt(5, exact_mul(local(0), local(1)))],
        )]);
        assert_eq!(out.len(), 1, "the range may be empty, got {out:#?}");
    }

    #[test]
    #[ignore = "guards PlainOverflow::Traps; the plain operator wraps"]
    fn test_unproven_exact_product_stays_in_a_for_of_over_an_empty_literal_range() {
        let out = run_block(vec![for_of_range(
            int_lit(5),
            int_lit(5),
            HirForPattern::Identifier(LocalId::new(7)),
            vec![let_stmt(5, exact_mul(local(0), local(1)))],
        )]);
        assert_eq!(out.len(), 1, "the loop never runs, got {out:#?}");
    }

    // ── invariant loads ─────────────────────────────────────────────

    fn field_of(receiver: HirExpr) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            Span::new(0, 1),
            HirType::I32,
            HirExprKind::Field(axle_hir::expr::HirFieldExpr {
                receiver: Box::new(receiver),
                index: 0,
                origin: TypeId::new(1),
                load_attrs: LoadAbiAttrs::default(),
                bytes: AccessBytes::default(),
                receiver_storage: Default::default(),
            }),
        )
    }

    fn obj_local(id: u32) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            Span::new(0, 1),
            HirType::HeapOwned(Box::new(HirType::User(TypeId::new(1)))),
            HirExprKind::Local(LocalId::new(id)),
        )
    }

    /// `while (..) { let s = obj.scale; }` — the body writes no memory, so
    /// the load is stable across iterations and lifts out.
    #[test]
    fn test_invariant_load_is_hoisted_when_the_body_writes_no_memory() {
        let out = run_block(vec![while_loop(vec![let_stmt(5, field_of(obj_local(0)))])]);
        assert_eq!(out.len(), 2, "hoisted let + while, got {out:#?}");
        assert!(matches!(out[0].kind, HirStmtKind::VariableDecl(_)));
    }

    /// The same load, in a body that stores through a place. `px[i]` may
    /// alias `obj`, and Axle has no analysis that says otherwise.
    #[test]
    fn test_invariant_load_stays_when_the_body_stores_through_a_place() {
        let store = HirStmt::new(
            HirStmtKind::Expression(HirExpr::new(
                HirNodeId::new(0),
                Span::new(0, 1),
                HirType::Unit,
                HirExprKind::Assign(HirAssignExpr {
                    target: HirLValue::Index {
                        receiver: Box::new(local(9)),
                        idx: Box::new(local(8)),
                        idx_signedness: IndexSignedness::default(),
                        check: Stamped::conservative(BoundsCheckPolicy::Checked),
                        len_source: HirLenSource::Unknown,
                        bytes: AccessBytes::default(),
                    },
                    value: Box::new(local(7)),
                }),
            )),
            Span::new(0, 1),
        );
        let out = run_block(vec![while_loop(vec![
            let_stmt(5, field_of(obj_local(0))),
            store,
        ])]);
        assert_eq!(out.len(), 1, "nothing hoisted, got {out:#?}");
    }

    /// A call may write through any pointer it was handed.
    #[test]
    fn test_invariant_load_stays_when_the_body_calls() {
        let call = HirStmt::new(
            HirStmtKind::Expression(HirExpr::new(
                HirNodeId::new(0),
                Span::new(0, 1),
                HirType::Unit,
                HirExprKind::Call(axle_hir::expr::HirCallExpr {
                    target: HirCallTarget::Function(axle_hir_core::ids::FunctionId::new(0)),
                    args: Vec::new(),
                    callee_span: Span::new(0, 1),
                    effect: Default::default(),
                }),
            )),
            Span::new(0, 1),
        );
        let out = run_block(vec![while_loop(vec![
            let_stmt(5, field_of(obj_local(0))),
            call,
        ])]);
        assert_eq!(out.len(), 1, "nothing hoisted, got {out:#?}");
    }

    /// A store `*p = v` as a standalone statement — the memory-write trigger
    /// the aliasing-floor tests need in a loop body.
    fn deref_store_stmt(ptr_local: u32, value: HirExpr) -> HirStmt {
        HirStmt::new(
            HirStmtKind::Expression(deref_store(ptr_local, value)),
            Span::new(0, 1),
        )
    }

    /// Aliasing-floor regression: `x` (local 0) is address-taken in an
    /// enclosing scope, so the loop body never shows the `&x`, and the body
    /// stores through a pointer (`*p = v`). That store may alias `x`, so a
    /// pure `let d = x*k` reading `x` must NOT be hoisted — its value is not
    /// stable across iterations, and hoisting it lifts a stale product before
    /// the loop.
    #[test]
    fn test_pure_init_reading_address_taken_local_stays_when_body_stores() {
        let mut addr = AddressTaken::default();
        addr.locals.insert(LocalId::new(0));
        let purity = HashMap::new();
        let may_throw = HashSet::new();
        let out = run_block_with_facts_and_addr(
            vec![while_loop(vec![
                deref_store_stmt(8, local(7)),
                let_stmt(5, mul(local(0), local(1))),
            ])],
            &purity,
            &may_throw,
            addr,
        );
        assert_eq!(
            out.len(),
            1,
            "nothing hoisted: x may be aliased by the store"
        );
        let HirStmtKind::While(w) = &out[0].kind else {
            panic!("expected while");
        };
        assert_eq!(w.body.stmts.len(), 2, "the store and the let both stay");
    }

    /// Control: the same body, but `x` is *not* address-taken. The store then
    /// cannot reach `x`, so the pure product is genuinely invariant and lifts
    /// out — the aliasing floor bites only when a binding truly escaped.
    #[test]
    fn test_pure_init_hoists_when_operand_is_not_address_taken() {
        let purity = HashMap::new();
        let may_throw = HashSet::new();
        let out = run_block_with_facts_and_addr(
            vec![while_loop(vec![
                deref_store_stmt(8, local(7)),
                let_stmt(5, mul(local(0), local(1))),
            ])],
            &purity,
            &may_throw,
            Default::default(),
        );
        assert_eq!(
            out.len(),
            2,
            "the invariant product lifts: no aliasing risk"
        );
        assert!(matches!(out[0].kind, HirStmtKind::VariableDecl(_)));
    }

    /// A bare local read computes nothing; hoisting it only churns the HIR.
    #[test]
    fn test_bare_leaf_init_is_not_hoisted() {
        let out = run_block(vec![while_loop(vec![let_stmt(5, local(0))])]);
        assert_eq!(out.len(), 1, "a bare `let x = y` stays put");
    }

    #[test]
    fn test_variant_operand_blocks_hoist() {
        // The operand local 0 is reassigned in the body → not invariant.
        let out = run_block(vec![while_loop(vec![
            let_stmt(5, mul(local(0), local(1))),
            assign_stmt(0, local(1)),
        ])]);
        // Nothing hoisted: single while statement, body keeps both stmts.
        assert_eq!(out.len(), 1);
        let HirStmtKind::While(w) = &out[0].kind else {
            panic!("expected while");
        };
        assert_eq!(w.body.stmts.len(), 2);
    }

    #[test]
    fn test_reassigned_candidate_local_not_hoisted() {
        // `let x = a*b; x = a;` — x is reassigned, so its init must stay.
        let out = run_block(vec![while_loop(vec![
            let_stmt(5, mul(local(0), local(1))),
            assign_stmt(5, local(0)),
        ])]);
        assert_eq!(out.len(), 1);
    }

    #[test]
    fn test_forof_invariant_hoisted_induction_blocks_variant() {
        // for i of 0..n {            let base = a*b;   (hoisted)
        //   let base = a*b;     →    for i of 0..n { let step = i*2; }
        //   let step = i*2;          (step reads induction i → stays)
        // }
        let out = run_block(vec![for_of_loop(
            HirForPattern::Identifier(LocalId::new(7)),
            vec![
                let_stmt(5, mul(local(0), local(1))),
                let_stmt(6, mul(local(7), local(2))),
            ],
        )]);
        // `base` lifts out; the for-of keeps only `step`.
        assert_eq!(out.len(), 2, "hoisted base + for-of, got {out:#?}");
        assert!(matches!(out[0].kind, HirStmtKind::VariableDecl(_)));
        let HirStmtKind::ForOf(fo) = &out[1].kind else {
            panic!("expected for-of");
        };
        assert_eq!(fo.body.stmts.len(), 1, "step (reads induction) stays");
    }

    #[test]
    fn test_forof_destructure_induction_blocks_hoist() {
        // for (a, b) of .. { let x = a*c; }  — x reads the destructured
        // induction `a`, so it must NOT be hoisted.
        let out = run_block(vec![for_of_loop(
            HirForPattern::Destructure(vec![LocalId::new(0), LocalId::new(1)]),
            vec![let_stmt(5, mul(local(0), local(2)))],
        )]);
        assert_eq!(out.len(), 1, "nothing hoisted: only the for-of");
        let HirStmtKind::ForOf(fo) = &out[0].kind else {
            panic!("expected for-of");
        };
        assert_eq!(fo.body.stmts.len(), 1, "init reading induction stays");
    }

    #[test]
    fn test_non_scalar_let_not_hoisted() {
        // A non-scalar `let p : i32[] = a*b;` (array type) must stay in the
        // body even with an otherwise-invariant init — hoisting it would
        // disturb drop / refcount timing the scalar gate protects against.
        let array_ty = HirType::Array {
            elem: Box::new(HirType::I32),
            size: ArraySize::Dynamic,
        };
        let out = run_block(vec![while_loop(vec![let_stmt_typed(
            5,
            array_ty,
            mul(local(0), local(1)),
        )])]);
        assert_eq!(out.len(), 1, "non-scalar let must not hoist");
        let HirStmtKind::While(w) = &out[0].kind else {
            panic!("expected while");
        };
        assert_eq!(w.body.stmts.len(), 1, "non-scalar let stays in body");
    }

    #[test]
    fn test_pure_invariant_hoisted_past_leading_break() {
        // while (..) { if (..) break; let x = a*b; use(x) }
        // `let x = a*b` is only conditionally reached (the break may skip it),
        // but hoisting is legal because `a*b` is pure and non-trapping, so
        // computing it unconditionally is unobservable. The break and the use of
        // x stay in the body.
        let break_in_if = HirStmt::new(
            HirStmtKind::If(axle_hir::stmt::HirIfStmt {
                condition: local(98),
                then_block: HirBlock::new(
                    vec![HirStmt::new(HirStmtKind::Break, Span::new(0, 1))],
                    Span::new(0, 1),
                ),
                else_arm: None,
            }),
            Span::new(0, 1),
        );
        let use_x = HirStmt::new(HirStmtKind::Expression(local(5)), Span::new(0, 1));
        let out = run_block(vec![while_loop(vec![
            break_in_if,
            let_stmt(5, mul(local(0), local(1))),
            use_x,
        ])]);
        assert_eq!(out.len(), 2, "hoisted let + while, got {out:#?}");
        assert!(matches!(out[0].kind, HirStmtKind::VariableDecl(_)));
        let HirStmtKind::While(w) = &out[1].kind else {
            panic!("expected while");
        };
        // The break (inside the if) and the use of x remain in the body.
        assert_eq!(w.body.stmts.len(), 2, "break + use(x) stay in body");
        assert!(matches!(w.body.stmts[0].kind, HirStmtKind::If(_)));
    }

    // ── do-while ────────────────────────────────────────────────────

    /// do { let x = a*b; } while (..)  →  let x = a*b; do { } while (..)
    /// The body runs ≥1×, so the hoist is even safer than for `while`.
    #[test]
    fn test_invariant_let_is_hoisted_before_do_while() {
        let out = run_block(vec![do_while_loop(vec![let_stmt(
            5,
            mul(local(0), local(1)),
        )])]);
        assert_eq!(out.len(), 2, "hoisted let + do-while, got {out:#?}");
        assert!(matches!(out[0].kind, HirStmtKind::VariableDecl(_)));
        let HirStmtKind::DoWhile(dw) = &out[1].kind else {
            panic!("expected do-while");
        };
        assert!(dw.body.stmts.is_empty(), "the invariant left the body");
    }

    /// A variant operand still blocks the hoist under `do-while` — the
    /// analysis is the same as `while`, only the arm differs.
    #[test]
    fn test_do_while_variant_operand_blocks_hoist() {
        let out = run_block(vec![do_while_loop(vec![
            let_stmt(5, mul(local(0), local(1))),
            assign_stmt(0, local(1)),
        ])]);
        assert_eq!(out.len(), 1, "nothing hoisted, got {out:#?}");
    }

    // ── C-style for ─────────────────────────────────────────────────

    /// for (let i = 0; i < n; i = i+1) {          let base = a*b;  (hoisted)
    ///     let base = a*b;                    →   for (…) { let step = i*2; }
    ///     let step = i*2;   (reads counter i → stays)
    /// }
    #[test]
    fn test_forloop_invariant_hoisted_with_fresh_init_local() {
        let init = let_stmt(7, mul(local(0), local(0)));
        let update = assign_expr(7, local(0));
        let out = run_block(vec![for_loop(
            Some(init),
            Some(update),
            vec![
                let_stmt(5, mul(local(0), local(1))),
                let_stmt(6, mul(local(7), local(2))),
            ],
        )]);
        assert_eq!(out.len(), 2, "hoisted base + for, got {out:#?}");
        assert!(matches!(out[0].kind, HirStmtKind::VariableDecl(_)));
        let HirStmtKind::ForLoop(fl) = &out[1].kind else {
            panic!("expected for");
        };
        assert_eq!(fl.body.stmts.len(), 1, "step (reads counter) stays");
    }

    /// for (; cond; ) { let base = a*b; } — no fresh-local `init`, so the
    /// guard refuses to rewrite and the invariant stays in the body.
    #[test]
    fn test_forloop_without_fresh_init_local_not_hoisted() {
        let out = run_block(vec![for_loop(
            None,
            None,
            vec![let_stmt(5, mul(local(0), local(1)))],
        )]);
        assert_eq!(out.len(), 1, "nothing hoisted: only the for");
        let HirStmtKind::ForLoop(fl) = &out[0].kind else {
            panic!("expected for");
        };
        assert_eq!(fl.body.stmts.len(), 1, "invariant stays without a counter");
    }

    /// An `init` that is a bare expression (not a declaration) offers no
    /// counter local, so the fresh-local guard still refuses the rewrite.
    #[test]
    fn test_forloop_non_decl_init_not_hoisted() {
        let init = assign_stmt(3, local(0));
        let out = run_block(vec![for_loop(
            Some(init),
            None,
            vec![let_stmt(5, mul(local(0), local(1)))],
        )]);
        assert_eq!(out.len(), 1, "nothing hoisted: only the for");
        let HirStmtKind::ForLoop(fl) = &out[0].kind else {
            panic!("expected for");
        };
        assert_eq!(fl.body.stmts.len(), 1, "invariant stays: init is no decl");
    }

    /// for (let i = 0; ..; *p = i) { let s = obj.scale; }
    /// The `update` stores through a place, so a hoisted load could go
    /// stale — the body writing no memory is not enough. The load stays.
    #[test]
    fn test_forloop_load_stays_when_update_writes_memory() {
        let init = let_stmt(7, mul(local(0), local(0)));
        let update = deref_store(8, local(7));
        let out = run_block(vec![for_loop(
            Some(init),
            Some(update),
            vec![let_stmt(5, field_of(obj_local(0)))],
        )]);
        assert_eq!(out.len(), 1, "load not hoisted: update writes memory");
        let HirStmtKind::ForLoop(fl) = &out[0].kind else {
            panic!("expected for");
        };
        assert_eq!(fl.body.stmts.len(), 1, "the load stays in the body");
    }

    /// The counter reassigned by `update` is variant: `let c = i*k` reading
    /// it must not hoist even though `k` is external.
    #[test]
    fn test_forloop_init_reading_counter_stays() {
        let init = let_stmt(7, mul(local(0), local(0)));
        let update = assign_expr(7, local(0));
        let out = run_block(vec![for_loop(
            Some(init),
            Some(update),
            vec![let_stmt(6, mul(local(7), local(2)))],
        )]);
        assert_eq!(out.len(), 1, "nothing hoisted: only the for");
        let HirStmtKind::ForLoop(fl) = &out[0].kind else {
            panic!("expected for");
        };
        assert_eq!(fl.body.stmts.len(), 1, "init reading the counter stays");
    }

    // ── pure, non-throwing call hoisting ─────────────────────────────

    fn call_fn(id: u32, args: Vec<HirExpr>) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            Span::new(0, 1),
            HirType::I32,
            HirExprKind::Call(axle_hir::expr::HirCallExpr {
                target: HirCallTarget::Function(FunctionId::new(id)),
                args,
                callee_span: Span::new(0, 1),
                effect: Default::default(),
            }),
        )
    }

    fn pure_facts(id: u32) -> (HashMap<FunctionId, PurityInfo>, HashSet<FunctionId>) {
        let mut purity = HashMap::new();
        purity.insert(
            FunctionId::new(id),
            PurityInfo {
                memory_effect: MemoryEffect::None,
                no_free: true,
                no_sync: true,
            },
        );
        (purity, HashSet::new())
    }

    /// `while (..) { let x = pure(a, b); }` — `pure` is stamped
    /// `memory(none)` and absent from `may_throw`; its args are external,
    /// the body writes no memory, so the call hoists whole.
    #[test]
    fn test_invariant_pure_call_is_hoisted_when_body_writes_no_memory() {
        let (purity, may_throw) = pure_facts(9);
        let out = run_block_with_facts(
            vec![while_loop(vec![let_stmt(
                5,
                call_fn(9, vec![local(0), local(1)]),
            )])],
            &purity,
            &may_throw,
        );
        assert_eq!(out.len(), 2, "hoisted call + while, got {out:#?}");
        assert!(matches!(out[0].kind, HirStmtKind::VariableDecl(_)));
        let HirStmtKind::While(w) = &out[1].kind else {
            panic!("expected while");
        };
        assert!(w.body.stmts.is_empty(), "the call left the body");
    }

    /// The same call, but the body also stores through a place — the
    /// `body_writes_memory` veto still applies to a pure call, so it stays.
    #[test]
    fn test_pure_call_stays_when_the_body_stores_through_a_place() {
        let (purity, may_throw) = pure_facts(9);
        let store = HirStmt::new(
            HirStmtKind::Expression(HirExpr::new(
                HirNodeId::new(0),
                Span::new(0, 1),
                HirType::Unit,
                HirExprKind::Assign(HirAssignExpr {
                    target: HirLValue::Deref(Box::new(local(3))),
                    value: Box::new(local(2)),
                }),
            )),
            Span::new(0, 1),
        );
        let out = run_block_with_facts(
            vec![while_loop(vec![
                let_stmt(5, call_fn(9, vec![local(0), local(1)])),
                store,
            ])],
            &purity,
            &may_throw,
        );
        assert_eq!(out.len(), 1, "nothing hoisted, got {out:#?}");
    }

    /// A callee missing from `facts.purity` (not proven pure) must not
    /// hoist — the conservative default is "keep in place".
    #[test]
    fn test_call_to_unclassified_function_not_hoisted() {
        let purity = HashMap::new();
        let may_throw = HashSet::new();
        let out = run_block_with_facts(
            vec![while_loop(vec![let_stmt(
                5,
                call_fn(9, vec![local(0), local(1)]),
            )])],
            &purity,
            &may_throw,
        );
        assert_eq!(out.len(), 1, "nothing hoisted: callee not proven pure");
    }

    /// A callee proven pure but present in `may_throw` must not hoist —
    /// moving it ahead of the loop could surface its exception at the
    /// wrong point (before a guard the loop body would have run first).
    #[test]
    fn test_pure_but_throwing_call_not_hoisted() {
        let (purity, mut may_throw) = pure_facts(9);
        may_throw.insert(FunctionId::new(9));
        let out = run_block_with_facts(
            vec![while_loop(vec![let_stmt(
                5,
                call_fn(9, vec![local(0), local(1)]),
            )])],
            &purity,
            &may_throw,
        );
        assert_eq!(out.len(), 1, "nothing hoisted: callee may throw");
    }

    /// A pure call whose argument is itself loop-variant must not hoist —
    /// `operands_all_external` still gates the call's operands.
    #[test]
    fn test_pure_call_with_variant_arg_not_hoisted() {
        let (purity, may_throw) = pure_facts(9);
        let out = run_block_with_facts(
            vec![while_loop(vec![
                let_stmt(5, call_fn(9, vec![local(0), local(1)])),
                assign_stmt(0, local(1)),
            ])],
            &purity,
            &may_throw,
        );
        assert_eq!(out.len(), 1, "nothing hoisted: arg 0 is reassigned");
    }

    // ── hoisting a buried invariant sub-expression ───────────────────

    fn add(a: HirExpr, b: HirExpr) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            Span::new(0, 1),
            HirType::I32,
            HirExprKind::ArithBinary(HirArithBinary {
                div: Default::default(),
                signedness: ScalarSignedness::default(),
                op: ArithOp::Add,
                lhs: Box::new(a),
                rhs: Box::new(b),
                unified_ty: HirType::I32,
                exactness: OverflowSafety::of(ArithOverflow::Wrapping),
            }),
        )
    }

    /// `while (..) { let y = w*h + i; i = i+1; }` — `w*h` is invariant but
    /// buried inside `+ i`, so the whole `let` fails `operands_all_external`
    /// and stays; LICM instead extracts `w*h` into a fresh preheader temp
    /// and leaves `let y = _licm + i;` behind.
    #[test]
    fn test_invariant_subexpr_extracted_from_a_larger_variant_term() {
        let out = run_block(vec![while_loop(vec![
            let_stmt(5, add(mul(local(0), local(1)), local(2))),
            assign_stmt(2, local(2)),
        ])]);
        assert_eq!(out.len(), 2, "hoisted temp + while, got {out:#?}");
        assert!(matches!(out[0].kind, HirStmtKind::VariableDecl(_)));
        let HirStmtKind::While(w) = &out[1].kind else {
            panic!("expected while");
        };
        assert_eq!(w.body.stmts.len(), 2, "the let + reassignment stay");
        let HirStmtKind::VariableDecl(vd) = &w.body.stmts[0].kind else {
            panic!("expected let");
        };
        let HirExprKind::ArithBinary(ab) = &vd.init.as_ref().expect("has init").kind else {
            panic!("expected add");
        };
        assert!(
            matches!(ab.lhs.kind, HirExprKind::Local(_)),
            "w*h replaced by the hoisted temp read, got {:#?}",
            ab.lhs
        );
        assert!(
            matches!(ab.rhs.kind, HirExprKind::Local(id) if id == LocalId::new(2)),
            "the variant operand is untouched"
        );
    }

    /// Control: `let sq = i*i;` looks like a candidate, but reads only
    /// the loop-mutated counter `i` on both sides — nothing is invariant,
    /// nothing hoists or extracts, whole or buried.
    #[test]
    fn test_wholly_variant_product_is_never_extracted() {
        let out = run_block(vec![while_loop(vec![
            let_stmt(5, mul(local(2), local(2))),
            assign_stmt(2, local(2)),
        ])]);
        assert_eq!(out.len(), 1, "nothing hoisted, got {out:#?}");
        let HirStmtKind::While(w) = &out[0].kind else {
            panic!("expected while");
        };
        assert_eq!(w.body.stmts.len(), 2, "both statements stay untouched");
        let HirStmtKind::VariableDecl(vd) = &w.body.stmts[0].kind else {
            panic!("expected let");
        };
        assert!(
            matches!(
                &vd.init.as_ref().expect("has init").kind,
                HirExprKind::ArithBinary(_)
            ),
            "the product is never rewritten into a hoisted temp read"
        );
    }

    // ── declines that a hoist would turn into a speculated trap or a stale read ──

    fn int_lit(v: i128) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            Span::new(0, 1),
            HirType::I32,
            HirExprKind::IntLiteral(v),
        )
    }

    fn binop(op: ArithOp, lhs: HirExpr, rhs: HirExpr) -> HirExpr {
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

    /// `arr[k]` over a bounds-checked receiver, as a read expression.
    fn index_read(recv_id: u32, idx_id: u32) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            Span::new(0, 1),
            HirType::I32,
            HirExprKind::Index(axle_hir::expr::HirIndexExpr {
                receiver: Box::new(local(recv_id)),
                idx: Box::new(local(idx_id)),
                idx_signedness: IndexSignedness::default(),
                check: Stamped::conservative(BoundsCheckPolicy::Checked),
                len_source: HirLenSource::Unknown,
                bytes: AccessBytes::default(),
            }),
        )
    }

    fn expr_stmt(e: HirExpr) -> HirStmt {
        HirStmt::new(HirStmtKind::Expression(e), Span::new(0, 1))
    }

    /// `while (..) { let x = arr[k]; }` — the bounds check aborts on a bad
    /// index, and a zero-trip loop never reaches it, so the read must stay in
    /// the body. The `obj.scale` twin cannot trap and does lift.
    #[test]
    fn test_invariant_index_read_stays_because_the_loop_may_not_run() {
        let kept = run_block(vec![while_loop(vec![let_stmt(5, index_read(0, 1))])]);
        assert_eq!(kept.len(), 1, "the checked read stays, got {kept:#?}");
        let lifted = run_block(vec![while_loop(vec![let_stmt(5, field_of(obj_local(0)))])]);
        assert_eq!(lifted.len(), 2, "the field read lifts, got {lifted:#?}");
    }

    /// `a / b` traps when `b` is zero and the loop may run zero times, so the
    /// division stays. `a / 8` cannot trap and lifts.
    #[test]
    fn test_invariant_integer_division_by_runtime_divisor_stays_in_the_loop() {
        let kept = run_block(vec![while_loop(vec![let_stmt(
            5,
            binop(ArithOp::Div, local(0), local(1)),
        )])]);
        assert_eq!(kept.len(), 1, "the runtime division stays, got {kept:#?}");
        let lifted = run_block(vec![while_loop(vec![let_stmt(
            5,
            binop(ArithOp::Div, local(0), int_lit(8)),
        )])]);
        assert_eq!(
            lifted.len(),
            2,
            "the literal division lifts, got {lifted:#?}"
        );
    }

    /// `let y = a / b + i;` with `i` reassigned: the quotient is buried in a
    /// variant term, and the extractor would move it ahead of a loop that may
    /// never run. The `a / 8` twin is extracted, proving the search does reach
    /// a division.
    #[test]
    fn test_invariant_division_buried_in_a_variant_term_is_not_extracted() {
        let kept = run_block(vec![while_loop(vec![
            let_stmt(5, add(binop(ArithOp::Div, local(0), local(1)), local(2))),
            assign_stmt(2, local(2)),
        ])]);
        assert_eq!(kept.len(), 1, "nothing extracted, got {kept:#?}");
        let extracted = run_block(vec![while_loop(vec![
            let_stmt(5, add(binop(ArithOp::Div, local(0), int_lit(8)), local(2))),
            assign_stmt(2, local(2)),
        ])]);
        assert_eq!(
            extracted.len(),
            2,
            "the literal quotient is extracted, got {extracted:#?}"
        );
    }

    /// `for (let k = …; ; x = x + 1) { let p = a * b; }` where the update
    /// reassigns the operand `a`: the body's product is not invariant across
    /// the update. The twin retargets the update at the counter alone, and the
    /// product lifts.
    #[test]
    fn test_forloop_update_reassigning_an_operand_blocks_hoist() {
        let init = let_stmt(7, mul(local(0), local(0)));
        let kept = run_block(vec![for_loop(
            Some(init.clone()),
            Some(assign_expr(0, local(9))),
            vec![let_stmt(5, mul(local(0), local(1)))],
        )]);
        assert_eq!(kept.len(), 1, "the update writes a, got {kept:#?}");
        let lifted = run_block(vec![for_loop(
            Some(init),
            Some(assign_expr(7, local(9))),
            vec![let_stmt(5, mul(local(0), local(1)))],
        )]);
        assert_eq!(
            lifted.len(),
            2,
            "the counter-only update lifts, got {lifted:#?}"
        );
    }

    /// `x` is address-taken in an enclosing scope, and the body makes an opaque
    /// call that may write through that address. The product reads `x`, so it
    /// stays. The twin makes the call pure: nothing in the body writes memory,
    /// and the product lifts.
    #[test]
    fn test_pure_init_reading_address_taken_local_stays_when_body_calls() {
        let addr_of_x = || {
            let mut addr = AddressTaken::default();
            addr.locals.insert(LocalId::new(0));
            addr
        };
        let purity = HashMap::new();
        let may_throw = HashSet::new();
        let kept = run_block_with_facts_and_addr(
            vec![while_loop(vec![
                expr_stmt(call_fn(9, Vec::new())),
                let_stmt(5, mul(local(0), local(1))),
            ])],
            &purity,
            &may_throw,
            addr_of_x(),
        );
        assert_eq!(
            kept.len(),
            1,
            "the opaque call may store to x, got {kept:#?}"
        );

        let (purity, may_throw) = pure_facts(9);
        let lifted = run_block_with_facts_and_addr(
            vec![while_loop(vec![
                expr_stmt(call_fn(9, Vec::new())),
                let_stmt(5, mul(local(0), local(1))),
            ])],
            &purity,
            &may_throw,
            addr_of_x(),
        );
        assert_eq!(
            lifted.len(),
            2,
            "the pure call writes nothing, got {lifted:#?}"
        );
    }

    /// The output of a first pass is a fixed point: the extracted temporary is a
    /// bare read, which is never an invariant computation of its own, so a
    /// second pass moves nothing further.
    #[test]
    fn test_licm_second_pass_moves_nothing_after_subexpr_extraction() {
        let input = vec![while_loop(vec![
            let_stmt(5, add(mul(local(0), local(1)), local(2))),
            assign_stmt(2, local(2)),
        ])];
        let once = run_block(input);
        assert_eq!(once.len(), 2, "first pass extracts w*h, got {once:#?}");
        let twice = run_block(once.clone());
        assert_eq!(twice.len(), 2, "second pass moves nothing, got {twice:#?}");
        let HirStmtKind::While(w) = &twice[1].kind else {
            panic!("expected while");
        };
        assert_eq!(w.body.stmts.len(), 2, "the let and the reassignment stay");
    }

    // ── statement-level writes ──────────────────────────────────────

    /// `dst[lo..hi] = src[lo..hi]` as the bulk statement `array_idioms` leaves
    /// behind: a store through `dst` that carries no `Assign` for the
    /// expression walk to find.
    fn array_copy_stmt(dst: u32, src: u32) -> HirStmt {
        HirStmt::new(
            HirStmtKind::ArrayCopy(axle_hir::stmt::HirArrayCopyStmt {
                dst: local(dst),
                src: local(src),
                elem_ty: HirType::I32,
                range: axle_hir::expr::HirRangeBinary {
                    inclusive: false,
                    lo: Box::new(local(7)),
                    hi: Box::new(local(8)),
                    signedness: Default::default(),
                },
                lower_mode: axle_hir_core::verdict::ArrayBulkMode::RuntimeIntrinsic,
                bounds: axle_hir_core::verdict::BulkBounds::Proven,
            }),
            Span::new(0, 1),
        )
    }

    /// A body whose only write is a bulk copy still vetoes the load hoist: the
    /// destination may be the very storage `obj.f` reads.
    #[test]
    fn test_invariant_load_stays_when_the_body_bulk_copies() {
        let out = run_block(vec![while_loop(vec![
            let_stmt(5, field_of(obj_local(0))),
            array_copy_stmt(9, 8),
        ])]);
        assert_eq!(out.len(), 1, "nothing hoisted, got {out:#?}");
    }

    /// A compiler-inserted release frees storage the load may have read.
    #[test]
    fn test_invariant_load_stays_when_the_body_frees() {
        let free = HirStmt::new(HirStmtKind::Free(local(9)), Span::new(0, 1));
        let out = run_block(vec![while_loop(vec![
            let_stmt(5, field_of(obj_local(0))),
            free,
        ])]);
        assert_eq!(out.len(), 1, "nothing hoisted, got {out:#?}");
    }

    /// Control: a body of statements that only sequence (a nested block holding
    /// a local assignment) writes no memory, so the load still lifts.
    #[test]
    fn test_invariant_load_hoists_past_a_block_that_writes_only_locals() {
        let nested = HirStmt::new(
            HirStmtKind::Block(HirBlock::new(
                vec![assign_stmt(3, local(4))],
                Span::new(0, 1),
            )),
            Span::new(0, 1),
        );
        let out = run_block(vec![while_loop(vec![
            let_stmt(5, field_of(obj_local(0))),
            nested,
        ])]);
        assert_eq!(out.len(), 2, "hoisted let + while, got {out:#?}");
    }
}

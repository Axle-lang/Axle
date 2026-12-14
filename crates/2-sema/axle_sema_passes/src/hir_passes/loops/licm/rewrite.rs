//! The rewrite: one [`Licm`] per function walks its statements bottom-up and
//! lifts what a loop body computes on every iteration out in front of it.
//!
//! Entry: a function body, the call facts the pass snapshotted and the
//! whole-function address-taken set. Exit: each loop's hoistable `let`s and
//! extracted sub-expressions in a pre-header before it.

use std::mem;

use axle_hir::expr::HirExpr;
use axle_hir::program::{HirFunction, NodeIdAllocator};
use axle_hir::stmt::{HirBlock, HirForLoopStmt, HirForPattern, HirStmt, HirStmtKind};
use axle_hir::visitor::{walk_stmt_rewrite, HirStmtRewrite};

use axle_sema_facts::place::addr_taken::{self, AddressTaken};

use super::first_iteration::{FirstIterationPrefix, LoopEntry};
use super::invariance::{self, HoistFacts, LoopDeps, OverflowTraps, SubexprExtractor};
use crate::hir_passes::LocalMinter;

/// Per-function LICM carrier: the whole-program call facts (read-only,
/// `Copy`), the pass-temporary local minter for extracted sub-expression
/// temporaries, and the shared node-id allocator those temporaries'
/// replacement reads are minted from.
pub(super) struct Licm<'a> {
    pub(super) facts: HoistFacts<'a>,
    pub(super) minter: LocalMinter,
    pub(super) ids: &'a mut NodeIdAllocator,
    /// Bindings whose address is taken anywhere in the function. When the
    /// loop body writes memory, every one of these is folded into the
    /// variant set — a store through an escaped pointer may have changed it
    /// even with no syntactic reassignment (see [`axle_sema_facts::place::addr_taken`]).
    pub(super) addr_taken: AddressTaken,
}

impl<'a> Licm<'a> {
    /// Hoist out of every loop of `function`.
    ///
    /// The whole-function aliasing floor is taken before the rewrite borrows
    /// the body mutably: a binding whose address escapes a loop can be mutated
    /// in place by a `*p = …` store the body's write scan cannot attribute to
    /// it (`axle_sema_facts::place::addr_taken`).
    pub(super) fn rewrite_function(
        function: &mut HirFunction,
        facts: HoistFacts<'a>,
        ids: &'a mut NodeIdAllocator,
    ) {
        let mut licm = Licm {
            facts,
            minter: LocalMinter::for_function(function),
            ids,
            addr_taken: addr_taken::collect(&function.body),
        };

        licm.rewrite_block(&mut function.body);
        licm.minter.commit_to(function);
    }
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
    /// Pull invariant `let`s out of a loop body into the pre-header.
    ///
    /// The two **iterating** loops carry an induction (`for-of`) or header
    /// slots (C-style `for`) that constrain invariance. The two **condition**
    /// loops (`while` / `do-while`) have neither, so the whole-body
    /// `pull_invariants` with no pattern applies to both; a `do-while` body
    /// runs at least once, so it alone may carry a trap out ahead of itself
    /// ([`LoopEntry::AlwaysRuns`]). Descent is the walker's job, so every other
    /// statement is left un-hoisted, never mis-descended.
    fn hoist(&mut self, stmt: HirStmt, out: &mut Vec<HirStmt>) {
        let span = stmt.span;

        match stmt.kind {
            HirStmtKind::ForOf(mut fo) => {
                let pattern = fo.pattern.clone();
                let entry = LoopEntry::of_for_of(&fo);
                let hoisted = self.pull_invariants(&mut fo.body, Some(&pattern), &[], entry);
                out.extend(hoisted);
                out.push(HirStmt::new(HirStmtKind::ForOf(fo), span));
            }
            HirStmtKind::ForLoop(mut fl) => {
                let hoisted = self.pull_for_loop_invariants(&mut fl);
                out.extend(hoisted);
                out.push(HirStmt::new(HirStmtKind::ForLoop(fl), span));
            }
            HirStmtKind::While(mut w) => {
                let hoisted = self.pull_invariants(
                    &mut w.body,
                    None,
                    &[&w.condition],
                    LoopEntry::MaybeSkipped,
                );
                out.extend(hoisted);
                out.push(HirStmt::new(HirStmtKind::While(w), span));
            }
            HirStmtKind::DoWhile(mut dw) => {
                let hoisted = self.pull_invariants(
                    &mut dw.body,
                    None,
                    &[&dw.condition],
                    LoopEntry::AlwaysRuns,
                );
                out.extend(hoisted);
                out.push(HirStmt::new(HirStmtKind::DoWhile(dw), span));
            }
            kind @ (HirStmtKind::VariableDecl(_)
            | HirStmtKind::Expression(_)
            | HirStmtKind::Return(_)
            | HirStmtKind::If(_)
            | HirStmtKind::Break
            | HirStmtKind::Continue
            | HirStmtKind::Throw(_)
            | HirStmtKind::TryCatch(_)
            | HirStmtKind::Synchronized(_)
            | HirStmtKind::Defer(_)
            | HirStmtKind::Free(_)
            | HirStmtKind::FreeArray { .. }
            | HirStmtKind::ReclaimSlot { .. }
            | HirStmtKind::StringFree(_)
            | HirStmtKind::MutexDestroy(_)
            | HirStmtKind::CloseStdlibHandle { .. }
            | HirStmtKind::CancelFutureHandle { .. }
            | HirStmtKind::StackDtor { .. }
            | HirStmtKind::DropOwnedObject { .. }
            | HirStmtKind::DropTraitObject { .. }
            | HirStmtKind::DropEnumPayload { .. }
            | HirStmtKind::DropArray { .. }
            | HirStmtKind::DropClosureEnv { .. }
            | HirStmtKind::SuperCall(_)
            | HirStmtKind::Block(_)
            | HirStmtKind::ArrayFill(_)
            | HirStmtKind::ArrayCopy(_)
            | HirStmtKind::ArrayMove(_)
            | HirStmtKind::NestedItem(_)
            | HirStmtKind::Error) => out.push(HirStmt::new(kind, span)),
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
        header: &[&HirExpr],
        entry: LoopEntry,
    ) -> Vec<HirStmt> {
        let mut deps = invariance::collect(body);

        if let Some(p) = pattern {
            invariance::add_induction(p, &mut deps);
        }

        // The test runs on every trip and sits outside `body.stmts`: what it
        // writes (`while (i++ < n)`) varies exactly as a body write does.
        for evaluated in header {
            invariance::add_expr_writes(evaluated, &mut deps);
        }

        let header_writes_memory = header
            .iter()
            .any(|evaluated| invariance::expr_writes_memory(evaluated, self.facts));
        // Whether a load may leave the loop at all, decided once for the
        // whole body: if anything in it writes memory, no read of memory
        // is stable.
        let loads = match header_writes_memory || invariance::body_writes_memory(body, self.facts) {
            true => LoadHoisting::Refused,
            false => LoadHoisting::Allowed,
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
    /// The test and `update` live outside `body.stmts`, so both their writes
    /// ([`invariance::add_expr_writes`]) and their potential memory stores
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
        let header = [fl.condition.as_ref(), fl.update.as_ref()];
        for evaluated in header.into_iter().flatten() {
            invariance::add_expr_writes(evaluated, &mut deps);
        }

        // A load leaves the loop only if neither the body nor the `update`
        // writes memory it might read.
        let writes_memory = invariance::body_writes_memory(&fl.body, self.facts)
            || header
                .into_iter()
                .flatten()
                .any(|evaluated| invariance::expr_writes_memory(evaluated, self.facts));
        let loads = match writes_memory {
            true => LoadHoisting::Refused,
            false => LoadHoisting::Allowed,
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
    /// ([`invariance::is_hoistable_load`]: a field read such as `obj.scale`, a
    /// cast, and arithmetic over them — never an `Index` or a `Deref`, which can
    /// abort when speculated) or a call to a function proven pure and
    /// non-throwing ([`invariance::is_hoistable_call`]; a callee that may abort
    /// leaves only where `overflow` says the abort would have fired first). The
    /// load gate is the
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
            || (loads_allowed && invariance::is_hoistable_call(init, self.facts, overflow));
        vd.ty.is_by_value_scalar()
            && !deps.mutated_locals.contains(&vd.local)
            && computable
            && invariance::operands_all_external(init, deps)
    }
}

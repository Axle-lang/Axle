//! Scalar loop-invariant code motion (LICM).
//!
//! Pipeline role: a `run_post_check` transform that lifts a loop body's
//! top-level `let x = <invariant pure arithmetic>` binding into a
//! pre-header *before* the loop, so the value is computed once instead of
//! every iteration — `for i of 0..n { let area = w * h; px[i] = area + i }`
//! evaluates `w * h` a single time.
//!
//! Conservative by construction (sound over fast):
//! - All four loop kinds are targeted. `while` and `for-of` hoist
//!   directly; `do-while` reuses the `while` path (its body runs at least
//!   once, so a pure hoist is even safer); the C-style `for`
//!   (`HirStmtKind::ForLoop`) is covered only when its `init` declares a
//!   fresh local — see below.
//! - Only a **top-level** `let` of the loop body is moved (never a
//!   sub-expression spliced out of a larger term, and nothing from a
//!   nested `if` / loop — those keep their original conditional context).
//! - The bound local must be a **by-value scalar** (no drop / refcount
//!   timing to disturb — `drop_insertion` already ran) and **never
//!   reassigned** in the body.
//! - The initialiser must be a non-trapping computation whose operands are
//!   **all defined outside the loop** (`operands_all_external` — none
//!   reassigned, address-taken, body-declared, or the induction). A hoisted
//!   local counts as outside for the statements that follow it, so a chain
//!   `let a = w*h; let b = a*s;` lifts whole. Two surfaces qualify:
//!   a pure-arithmetic tree (`is_hoistable_init`), always; and a read of
//!   memory (`is_hoistable_load`: `obj.scale`, `arr[k]`, `*p`, a cast)
//!   **only when the body writes no memory at all** (`body_writes_memory`)
//!   — Axle has no alias analysis, and `record_binding_write` deliberately
//!   ignores stores *through* a binding, so nothing weaker would be sound.
//!
//! Hoisting a pure non-trapping value ahead of a possibly-zero-trip loop
//! is observationally free: the worst case is one wasted computation whose
//! result `dce` then removes. The same non-trappability is what makes a
//! top-level `let x = a*b` legal to hoist even when a leading conditional
//! `break` / `continue` / `return` / `throw` means the body may never
//! actually reach it — evaluating a pure, side-effect-free, non-trapping
//! value unconditionally before the loop cannot be observed.
//!
//! Nested loops hoist into their own pre-header first: the rewrite
//! descends bottom-up via the central walker, so an invariant lifted out
//! of an inner loop becomes a top-level statement of the enclosing body
//! *before* that body's `pull_invariants` runs, and is re-hoisted by the
//! outer loop within the same pass — no fixpoint iteration is needed.
//!
//! The C-style `for` (`HirStmtKind::ForLoop`) needs care because its
//! `init` / `update` operands live outside `body.stmts` and are not seen
//! by [`invariance::collect`]. It is rewritten **only** when its `init`
//! declares a fresh local: that local is the induction counter, folded
//! into the variant set exactly as a `for-of` pattern is, and the
//! `update` slot is folded into both the variant set
//! ([`invariance::add_expr_writes`]) and the memory-write test
//! ([`invariance::expr_writes_memory`]) before the body is partitioned. A
//! `for` with no fresh-local `init` (`for (; cond; )`) is left untouched —
//! there is no counter to exclude, so soundness could not be guaranteed.
//!
//! Two more surfaces ride the same invariance machinery:
//! - A `Call` to a top-level function proven pure (`memory(none)`) and
//!   non-throwing joins the whole-`let` hoist exactly like a pure
//!   arithmetic tree ([`invariance::is_hoistable_call`]), still gated by
//!   `body_writes_memory` (a pure call cannot move if the body writes
//!   memory the call's *caller* — not the call itself — could observe
//!   through an alias `record_binding_write` cannot see). The purity /
//!   may-throw verdicts are read from a snapshot [`run`] takes via the
//!   canonical `hir_analyses::purity` / `may_throw` passes: those are
//!   official phase-3 stamps computed in `run_analyses`, which runs
//!   strictly after this transform, so LICM takes its own snapshot now
//!   and `run_analyses` recomputes the authoritative one afterward on the
//!   final post-transform HIR — the snapshot never reaches codegen.
//! - A hoistable pure-arithmetic sub-expression **buried inside** a
//!   larger, still-variant top-level statement is extracted into its own
//!   preheader temporary ([`invariance::extract_subexprs`]), minted via
//!   [`LocalMinter::for_function`] — never `max(locals) + 1`, which
//!   aliases a live `for` / `for-of` induction bound to a phi with no
//!   backing `HirLocal`.

mod invariance;
mod load_hoist;

use std::mem;

use axle_diagnostics::Span;
use axle_hir::visitor::{walk_stmt_rewrite, HirStmtRewrite};
use axle_hir::{
    HirBlock, HirForLoopStmt, HirForPattern, HirProgram, HirStmt, HirStmtKind, NodeIdAllocator,
};

use axle_hir_facts::place::addr_taken::{self, AddressTaken};

use crate::hir_analyses::{may_throw, purity};
use crate::hir_passes::LocalMinter;
use invariance::{HoistFacts, LoopDeps};

/// Hoist loop-invariant scalar `let`s, pure non-throwing calls, and
/// buried invariant sub-expressions out of every function's loops.
pub(super) fn run(program: &mut HirProgram) {
    // `purity` / `may_throw` are official phase-3 stamps (`run_analyses`,
    // which runs after this transform — see the module docs); LICM needs
    // a call's verdict now, so it takes its own snapshot via the same
    // canonical analyses. `run_analyses` recomputes both afterward on the
    // final post-transform HIR, superseding this snapshot for every
    // downstream (codegen) reader.
    purity::run(program);
    may_throw::compute(program);
    let purity = program.purity.clone();
    let may_throw = program.may_throw.clone();
    let mut ids = program.take_node_id_allocator();
    for f in program.iter_user_functions_mut() {
        // Whole-function aliasing floor: a binding whose address escapes the
        // loop can be mutated in place by a `*p = …` store the body's write
        // scan cannot attribute to it (`axle_hir_facts::place::addr_taken` module docs). Computed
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
    /// even with no syntactic reassignment (see [`axle_hir_facts::place::addr_taken`]).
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
                let hoisted = self.pull_invariants(&mut fo.body, Some(&pattern));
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
    /// once, so hoisting a pure invariant ahead of it is even safer than
    /// for `while` (the moved computation is not even speculatively
    /// wasted). Any non-loop statement passes through unchanged.
    fn hoist_condition_loop(&mut self, kind: HirStmtKind, span: Span, out: &mut Vec<HirStmt>) {
        match kind {
            HirStmtKind::While(mut w) => {
                let hoisted = self.pull_invariants(&mut w.body, None);
                out.extend(hoisted);
                out.push(HirStmt::new(HirStmtKind::While(w), span));
            }
            HirStmtKind::DoWhile(mut dw) => {
                let hoisted = self.pull_invariants(&mut dw.body, None);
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
    /// needed. `self.minter` / `self.ids` are only touched by the
    /// sub-expression extraction; the whole-statement hoist mints
    /// nothing (it moves an existing statement verbatim).
    fn pull_invariants(
        &mut self,
        body: &mut HirBlock,
        pattern: Option<&HirForPattern>,
    ) -> Vec<HirStmt> {
        let mut deps = invariance::collect(body);
        if let Some(p) = pattern {
            invariance::add_induction(p, &mut deps);
        }
        // Whether a load may leave the loop at all, decided once for the
        // whole body: if anything in it writes memory, no read of memory
        // is stable.
        let loads_hoistable = !invariance::body_writes_memory(body, self.facts);
        // The same memory write can reach an address-taken scalar through an
        // escaped pointer, changing it with no syntactic reassignment the
        // dep scan would see. Fold those bindings into the variant set so a
        // pure-arithmetic init reading one is never hoisted stale.
        if !loads_hoistable {
            poison_address_taken(&mut deps, &self.addr_taken);
        }
        let mut hoisted = drain_hoistable(body, &mut deps, loads_hoistable, self.facts);
        hoisted.extend(invariance::extract_subexprs(
            body,
            &deps,
            &mut self.minter,
            self.ids,
        ));
        hoisted
    }

    /// Pull invariant `let`s / pure calls out of a C-style
    /// `for (init; cond; update)`.
    ///
    /// Rewritten only when `init` **declares a fresh local** (returns
    /// nothing otherwise): that local is the induction counter `update`
    /// reassigns, so it is folded into the variant set exactly as a
    /// `for-of` pattern is, and a `for` with no such binding offers no
    /// counter to exclude. `update` lives outside `body.stmts`, so both
    /// its writes ([`invariance::add_expr_writes`]) and its potential
    /// memory stores ([`invariance::expr_writes_memory`]) are folded in
    /// by hand before the body is partitioned — [`invariance::collect`]
    /// never sees the header slots.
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
        let loads_hoistable = !invariance::body_writes_memory(&fl.body, self.facts)
            && !fl
                .update
                .as_ref()
                .is_some_and(|u| invariance::expr_writes_memory(u, self.facts));
        // A memory write (body or `update`) may reach an address-taken scalar
        // through an escaped pointer — fold those bindings into the variant
        // set so an init reading one is never hoisted stale.
        if !loads_hoistable {
            poison_address_taken(&mut deps, &self.addr_taken);
        }
        let mut hoisted = drain_hoistable(&mut fl.body, &mut deps, loads_hoistable, self.facts);
        hoisted.extend(invariance::extract_subexprs(
            &mut fl.body,
            &deps,
            &mut self.minter,
            self.ids,
        ));
        hoisted
    }
}

/// Fold every whole-function address-taken binding into `deps` as variant.
/// Called once the loop is known to write memory: a store through a pointer
/// that escaped an enclosing `&x` may then have changed `x` with no
/// reassignment the dep scan can see, so a pure-arithmetic init reading it
/// must not be hoisted stale (see [`axle_hir_facts::place::addr_taken`]).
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
fn drain_hoistable(
    body: &mut HirBlock,
    deps: &mut LoopDeps,
    loads_hoistable: bool,
    facts: HoistFacts,
) -> Vec<HirStmt> {
    let mut hoisted = Vec::new();
    let mut kept = Vec::with_capacity(body.stmts.len());
    for stmt in mem::take(&mut body.stmts) {
        if is_candidate(&stmt, deps, loads_hoistable, facts) {
            if let HirStmtKind::VariableDecl(vd) = &stmt.kind {
                deps.body_decls.remove(&vd.local);
            }
            hoisted.push(stmt);
        } else {
            kept.push(stmt);
        }
    }
    body.stmts = kept;
    hoisted
}

/// A top-level `let x = e` whose local is a never-reassigned scalar and
/// whose `e` is a loop-invariant non-trapping computation.
///
/// `e` is a pure-arithmetic tree ([`invariance::is_hoistable_init`]),
/// always; or — when the body writes no memory — a read of it
/// ([`invariance::is_hoistable_load`]: `obj.scale`, `arr[k]`, `*p`, and
/// arithmetic over them) or a call to a function proven pure and
/// non-throwing ([`invariance::is_hoistable_call`]). The `loads_hoistable`
/// gate is the whole of the anti-aliasing proof for both surfaces, so it
/// is decided over the entire body, not per statement, and doubles as the
/// veto for a pure call: the call itself touches no memory, but the
/// *caller*'s body might still write something the call's result would
/// need to have observed had it stayed in place.
fn is_candidate(stmt: &HirStmt, deps: &LoopDeps, loads_hoistable: bool, facts: HoistFacts) -> bool {
    let HirStmtKind::VariableDecl(vd) = &stmt.kind else {
        return false;
    };
    let Some(init) = &vd.init else {
        return false;
    };
    let computable = invariance::is_hoistable_init(init)
        || (loads_hoistable && invariance::is_hoistable_load(init))
        || (loads_hoistable && invariance::is_hoistable_call(init, facts));
    vd.ty.is_by_value_scalar()
        && !deps.mutated_locals.contains(&vd.local)
        && computable
        && invariance::operands_all_external(init, deps)
}

#[cfg(test)]
mod tests {
    use std::collections::{HashMap, HashSet};

    use axle_ast::Mutability;
    use axle_diagnostics::Span;
    use axle_hir::analysis::{MemoryEffect, PurityInfo};
    use axle_hir::{
        AccessBytes, ArithOp, ArraySize, BoundsCheckPolicy, FunctionId, HirArithBinary,
        HirAssignExpr, HirCallTarget, HirExpr, HirExprKind, HirLValue, HirLenSource, HirNodeId,
        HirType, HirVariableDecl, HirWhileStmt, IndexSignedness, LoadAbiAttrs, LocalId,
        ScalarSignedness, TypeId,
    };

    use super::*;

    fn local(id: u32) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            Span::new(0, 1),
            HirType::I32,
            HirExprKind::Local(LocalId::new(id)),
        )
    }

    fn mul(a: HirExpr, b: HirExpr) -> HirExpr {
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
                exactness: Default::default(),
            }),
        )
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
        use axle_hir::{HirForOfStmt, HirRangeBinary, RangeSignedness};
        let range = HirExpr::new(
            HirNodeId::new(0),
            Span::new(0, 1),
            HirType::I32,
            HirExprKind::RangeBinary(HirRangeBinary {
                inclusive: false,
                lo: Box::new(HirExpr::new(
                    HirNodeId::new(0),
                    Span::new(0, 1),
                    HirType::I32,
                    HirExprKind::IntLiteral(0),
                )),
                hi: Box::new(local(50)),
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
    /// the T1.2 call-hoisting tests need a `FunctionId` stamped pure /
    /// non-throwing (or deliberately not).
    fn run_block_with_facts(
        stmts: Vec<HirStmt>,
        purity: &HashMap<FunctionId, PurityInfo>,
        may_throw: &HashSet<FunctionId>,
    ) -> Vec<HirStmt> {
        run_block_with_facts_and_addr(stmts, purity, may_throw, Default::default())
    }

    /// [`run_block_with_facts`] with a caller-supplied whole-function
    /// address-taken set — the B6 aliasing-floor tests need a binding marked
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
            HirStmtKind::DoWhile(axle_hir::HirDoWhileStmt {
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

    // ── invariant loads ─────────────────────────────────────────────

    fn field_of(receiver: HirExpr) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            Span::new(0, 1),
            HirType::I32,
            HirExprKind::Field(axle_hir::HirFieldExpr {
                receiver: Box::new(receiver),
                index: 0,
                origin: TypeId::new(1),
                load_attrs: LoadAbiAttrs::default(),
                bytes: AccessBytes::default(),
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
                        check: BoundsCheckPolicy::default(),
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
                HirExprKind::Call(axle_hir::HirCallExpr {
                    target: HirCallTarget::Function(axle_hir::FunctionId::new(0)),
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
    /// the B6 aliasing-floor tests need in a loop body.
    fn deref_store_stmt(ptr_local: u32, value: HirExpr) -> HirStmt {
        HirStmt::new(
            HirStmtKind::Expression(deref_store(ptr_local, value)),
            Span::new(0, 1),
        )
    }

    /// B6 regression: `x` (local 0) is address-taken in an enclosing scope,
    /// so the loop body never shows the `&x`, and the body stores through a
    /// pointer (`*p = v`). That store may alias `x`, so a pure `let d = x*k`
    /// reading `x` must NOT be hoisted — its value is not stable across
    /// iterations. Before the fix, the pure-arith hoist ignored the write and
    /// lifted a stale product before the loop.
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
        // `let x = a*b` is a top-level body statement only *conditionally*
        // reached (a leading break may skip it). Hoisting it ahead of the
        // loop is legal precisely because `a*b` is pure and non-trapping —
        // computing it unconditionally is unobservable. The break and the
        // use of x must remain in the body.
        let break_in_if = HirStmt::new(
            HirStmtKind::If(axle_hir::HirIfStmt {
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

    // ── T1.2: pure, non-throwing call hoisting ───────────────────────

    fn call_fn(id: u32, args: Vec<HirExpr>) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            Span::new(0, 1),
            HirType::I32,
            HirExprKind::Call(axle_hir::HirCallExpr {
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

    // ── T1.3: hoisting a buried invariant sub-expression ─────────────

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
                exactness: Default::default(),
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
}

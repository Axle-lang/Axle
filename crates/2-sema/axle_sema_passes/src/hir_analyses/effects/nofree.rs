//! Call-graph `nofree` classification — raises the LLVM `nofree` attribute onto
//! every user function whose execution provably frees no memory the caller can
//! observe, directly or transitively.
//!
//! Entry: a whole [`HirProgram`] with [`super::purity`] and [`super::arena_usage`]
//! already run. Exit: `program.purity[f].no_free` set for every proven user
//! function — the field codegen reads through `functions::declare`.
//!
//! The verdict is written through [`super::purity::raise_no_free`], the purity
//! table's only other write window. That door only ever raises, never clears a
//! field [`super::purity`] set, so the two derivations compose in either order.
//!
//! ## What frees
//!
//! A function frees when its body carries any of:
//!
//! - a compiler-inserted teardown **statement** — `StmtSideEffect::Releases`,
//!   the one exhaustive enumeration of that family, so a new freeing statement
//!   kind breaks the build until classified;
//! - a refcount / ownership release **expression** (`RefcountDec`, `ShareOwned`,
//!   `TryUnwrapShared`, `WeakDec`) or a concurrency-driving one (`Spawn`, `Await`,
//!   `AsyncBlock`, `AwaitTimeout`, `CoroCreate`, `JoinCreate`) running opaque code;
//! - an arena allocation (`uses_arena`) — the function emits
//!   `axle_arena_reset_to_mark` at every exit;
//! - a call to an unknown callee (`TraitMethod` / `Indirect` / `Import`) or a
//!   native not proven `nofree` by the [`super::purity`] whitelist.
//!
//! ## Safe direction
//!
//! Stamping `nofree` on a function that does free is a miscompile: LLVM hoists
//! a load across the freeing call onto dangling memory.
//!
//! So every unknown resolves to "may free" — an unresolved callee, an opaque
//! target, an un-whitelisted native. Missing a freeing op costs only the hoist,
//! never correctness.
//!
//! One body walk per function collects the local-free seed and the concrete
//! user-callee edges; the taint then propagates up the caller graph, as in
//! [`super::may_throw`]. A function absent from the may-free set is `nofree`.
//!
//! Every user function that holds a body files one decision-journal line: the
//! rule it was proven free-free under, or the first premise it lacked
//! (`verdict`, `journal`).

use std::collections::{HashMap, HashSet};

use axle_hir_core::ids::FunctionId;

use axle_hir::expr::{HirExpr, HirExprKind};
use axle_hir::program::HirProgram;
use axle_hir::stmt::{HirStmt, StmtSideEffect};
use axle_hir::visitor::{walk_hir_block, walk_hir_expr, walk_hir_stmt, HirVisit};

use axle_sema_decisions::recording;
use axle_sema_facts::call::from_hir::{self, EdgeSemantics, TraitPolicy};
use axle_sema_facts::call::sites::CallSites;
use axle_sema_kernel::dataflow;

use crate::hir_analyses::purity;

use verdict::{FreeCause, FreeSpread};

mod journal;
#[cfg(test)]
mod journal_tests;
mod verdict;

/// The schedule row's label, shared by the row and the decision journal.
pub(crate) const PASS_NAME: &str = "nofree";

/// Raise `no_free` on every user function whose transitive callee set
/// never frees. Run once, after [`purity`] (whose native whitelist this
/// reads) and `arena_usage` (whose `uses_arena` flag this reads).
pub(crate) fn run(program: &mut HirProgram) {
    // One shared build. Slots stay opaque: this pass does not hold the
    // dispatch rows, and a vtable call it cannot expand must taint.
    let sites = match from_hir::build(program, EdgeSemantics::EverySite, TraitPolicy::Opaque) {
        Ok(sites) => sites,
        Err(refusal) => {
            // No trustworthy edge, so nothing is proven free-free. Every function
            // keeps whatever `nofree` it already had: the direction that loses
            // hoisting, never soundness.
            journal::file_call_graph_refusal(&refusal);
            return;
        }
    };

    let (seeds, causes) = free_seeds(program, &sites);

    // Node **positions** throughout, never `FunctionId.0`: `preds()` is indexed
    // by position, the two coincide only because ids are minted densely, and
    // mixing them carries a taint to whichever function sits at that row rather
    // than panicking. The ids come back once, at the end, off the payloads.
    let callers = sites.graph.preds();
    let may_free_nodes = dataflow::propagate(seeds, |g| {
        callers
            .get(g as usize)
            .map_or(&[][..], |c| c.as_slice())
            .iter()
            .map(|&n| n as u32)
            .collect::<Vec<_>>()
    });
    let may_free: HashSet<FunctionId> = may_free_nodes
        .iter()
        .filter_map(|&n| sites.graph.nodes().get(n as usize).copied())
        .collect();
    if recording() {
        let spread = FreeSpread {
            causes,
            may_free: may_free_nodes,
        };
        spread.file(program, &sites);
    }

    // A user function the taint never reached frees nothing, directly or
    // transitively — raise `nofree`. `or_default` preserves any
    // `memory_effect` the purity pass already stamped.
    let nofree_ids: Vec<FunctionId> = program
        .iter_user_functions()
        .filter(|f| !may_free.contains(&f.id))
        .map(|f| f.id)
        .collect();

    // Handed to the module that owns the table rather than written here: the
    // purity summary has two derivations and must not have two writers, or the
    // question "what can put a `no_free` on a function" has no single answer to
    // read.
    purity::raise_no_free(program, nofree_ids);
}

/// The call-graph nodes that free by their own body, each with the cause, and
/// the seeds the taint starts from.
fn free_seeds(program: &HirProgram, sites: &CallSites) -> (Vec<u32>, HashMap<u32, FreeCause>) {
    let mut seeds: Vec<u32> = Vec::new();
    let mut causes: HashMap<u32, FreeCause> = HashMap::new();
    for (node, f) in program.functions.iter().enumerate() {
        // A native body is foreign. One proven `no_free` by its stamped purity is
        // safe; every other may free, so it seeds the taint the edges carry to its
        // callers. Seeding here (not per call site) lets the shared graph hold the edge.
        if f.is_native {
            if !program.purity.get(&f.id).is_some_and(|p| p.no_free) {
                seeds.push(node as u32);
            }
            continue;
        }

        // An arena-using body resets the arena at exit — a free.
        let mut scan = LocalFree {
            cause: f.uses_arena.then_some(FreeCause::ResetsArena),
        };
        walk_hir_block(&mut scan, &f.body);

        // Every unresolved site taints, **including** a stdlib handle class'
        // constructor — the opposite reading from `may_throw`, and for the same
        // reason the graph reports the edge instead of ruling on it: the miss
        // costs a lost `nofree`, never soundness.
        //
        // `is_none_or` rather than `is_some_and`: a row this pass cannot read is
        // an unclassified one, and losing a `nofree` and granting one are not
        // equally wrong.
        let unresolved = sites.unresolved.get(node).is_none_or(|e| !e.is_empty());
        let cause = scan
            .cause
            .or(unresolved.then_some(FreeCause::UnresolvedCall));
        if let Some(cause) = cause {
            seeds.push(node as u32);
            causes.insert(node as u32, cause);
        }
    }
    (seeds, causes)
}

/// The frees a body performs itself, independent of who it calls.
///
/// Seeded with `uses_arena` (an arena-using body resets the arena at exit) and
/// set by any freeing statement or expression, keeping the first. What its
/// callees do is the graph's business, not this walk's.
#[derive(Default)]
struct LocalFree {
    cause: Option<FreeCause>,
}

impl LocalFree {
    fn frees(&mut self, cause: FreeCause) {
        self.cause.get_or_insert(cause);
    }
}

impl HirVisit for LocalFree {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        // Every compiler-inserted teardown frees, or runs a destructor that
        // frees owned fields. The rest free nothing of their own — a
        // `synchronized` is a lock, and the base constructor `super(...)` runs
        // is an edge of the graph — and the descent below still scans their
        // expressions and blocks.
        match stmt.kind.side_effect() {
            StmtSideEffect::Releases => self.frees(FreeCause::ReleasesStorage),
            StmtSideEffect::RunsBaseConstructor
            | StmtSideEffect::Synchronizes
            | StmtSideEffect::WritesElements { .. }
            | StmtSideEffect::ThroughItsExpressions => {}
        }
        walk_hir_stmt(self, stmt);
    }

    fn visit_expr(&mut self, expr: &HirExpr) {
        match &expr.kind {
            HirExprKind::Prefetch(_) => {}

            // Compiler-inserted refcount / ownership releases free at zero, and the
            // concurrency nodes run opaque user code that frees. New free-driving
            // expression kinds must be registered here; statement teardowns are
            // enumerated in `visit_stmt`.
            HirExprKind::RefcountDec { .. }
            | HirExprKind::ShareOwned(_)
            | HirExprKind::TryUnwrapShared(_)
            | HirExprKind::WeakDec(_) => self.frees(FreeCause::ReleasesStorage),
            HirExprKind::Spawn(_)
            | HirExprKind::AsyncBlock(_)
            | HirExprKind::Await(_)
            | HirExprKind::AwaitTimeout(_)
            | HirExprKind::CoroCreate(_)
            | HirExprKind::JoinCreate(_) => self.frees(FreeCause::RunsOpaqueCode),

            // A call frees nothing *here*: what its callee does travels along
            // the graph edge instead, so this walk stays body-local.
            HirExprKind::Call(_) => {}

            // Every remaining kind is non-freeing: reads, operators, allocations,
            // aggregate builders, count bumps, casts, closures. No wildcard, so a
            // new free-driving kind breaks this build rather than stamping a caller
            // `nofree` and letting LLVM hoist across the free.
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
            | HirExprKind::Index(_)
            | HirExprKind::ArrayLen(_)
            | HirExprKind::ScopedPath { .. }
            | HirExprKind::EnumCtor { .. }
            | HirExprKind::SelfExpr
            | HirExprKind::ArithBinary(_)
            | HirExprKind::CmpBinary(_)
            | HirExprKind::LogicBinary(_)
            | HirExprKind::BitBinary(_)
            | HirExprKind::RangeBinary(_)
            | HirExprKind::StringConcat { .. }
            | HirExprKind::Unary(_)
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
            | HirExprKind::Assign(_)
            | HirExprKind::Compound(_)
            | HirExprKind::IncDec(_)
            | HirExprKind::Deref(_)
            | HirExprKind::AddrOf(_)
            | HirExprKind::RefcountInc { .. }
            | HirExprKind::Downgrade(_)
            | HirExprKind::UpgradeWeak(_)
            | HirExprKind::Cast(_)
            | HirExprKind::TypeCheck(_)
            | HirExprKind::HandleIsDone(_)
            | HirExprKind::HandleIsAlive(_)
            | HirExprKind::Lambda(_)
            | HirExprKind::FnValue(_)
            | HirExprKind::Closure(_)
            | HirExprKind::EnvCapture(_)
            | HirExprKind::Error => {}
        }
        walk_hir_expr(self, expr);
    }
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir_core::ids::{HirNodeId, ImportId, LocalId, TypeId};
    use axle_hir_core::ty::HirType;
    use axle_hir_core::verdict::{ArrayElementCleanup, MemoryEffect, PurityInfo};

    use axle_hir::expr::{HirCallExpr, HirCallTarget, HirExpr, HirExprKind};
    use axle_hir::program::HirFunction;
    use axle_hir::stmt::{HirBlock, HirElse, HirIfStmt, HirStmt, HirStmtKind, HirWhileStmt};

    use super::*;

    fn sp() -> Span {
        Span::dummy()
    }

    fn ret0() -> HirStmt {
        HirStmt::new(
            HirStmtKind::Return(Some(HirExpr::new(
                HirNodeId::new(0),
                sp(),
                HirType::I64,
                HirExprKind::IntLiteral(0),
            ))),
            sp(),
        )
    }

    /// A free function whose body is `return <call to `callee`>;` (or
    /// `return 0;` when `callee` is `None`).
    fn func(id: u32, callee: Option<u32>) -> HirFunction {
        let stmt = match callee {
            Some(c) => HirStmt::new(
                HirStmtKind::Expression(HirExpr::new(
                    HirNodeId::new(0),
                    sp(),
                    HirType::I64,
                    HirExprKind::Call(HirCallExpr {
                        target: HirCallTarget::Function(FunctionId::new(c)),
                        args: vec![],
                        callee_span: sp(),
                        effect: Default::default(),
                    }),
                )),
                sp(),
            ),
            None => ret0(),
        };
        HirFunction {
            id: FunctionId::new(id),
            body: HirBlock::new(vec![stmt], sp()),
            return_type: HirType::I64,
            ..Default::default()
        }
    }

    fn program_of(funcs: Vec<HirFunction>) -> HirProgram {
        let mut p = HirProgram::default();
        p.functions = funcs;
        p
    }

    /// A pure body (no teardown, no calls) is stamped `nofree`.
    #[test]
    fn test_nofree_pure_function_is_stamped_nofree() {
        let mut p = program_of(vec![func(0, None)]);
        run(&mut p);
        assert!(
            p.purity.get(&FunctionId::new(0)).is_some_and(|i| i.no_free),
            "a pure body frees nothing"
        );
    }

    /// A body that carries a `drop x` teardown is NOT `nofree`.
    #[test]
    fn test_nofree_function_that_frees_is_not_stamped() {
        let free_stmt = HirStmt::new(
            HirStmtKind::Free(HirExpr::new(
                HirNodeId::new(0),
                sp(),
                HirType::I64,
                HirExprKind::IntLiteral(0),
            )),
            sp(),
        );
        let f = HirFunction {
            id: FunctionId::new(0),
            body: HirBlock::new(vec![free_stmt], sp()),
            ..Default::default()
        };
        let mut p = program_of(vec![f]);
        run(&mut p);
        assert!(
            !p.purity.get(&FunctionId::new(0)).is_some_and(|i| i.no_free),
            "a freeing body must not be stamped nofree"
        );
    }

    /// A function that transitively calls a freeing function is NOT
    /// `nofree`; the freeing taint flows up the call graph.
    #[test]
    fn test_nofree_transitive_caller_of_freeing_fn_is_not_stamped() {
        // f0 frees; f1 calls f0.
        let free_stmt = HirStmt::new(
            HirStmtKind::Free(HirExpr::new(
                HirNodeId::new(0),
                sp(),
                HirType::I64,
                HirExprKind::IntLiteral(0),
            )),
            sp(),
        );
        let f0 = HirFunction {
            id: FunctionId::new(0),
            body: HirBlock::new(vec![free_stmt], sp()),
            ..Default::default()
        };
        let f1 = func(1, Some(0));
        let mut p = program_of(vec![f0, f1]);
        run(&mut p);
        assert!(
            !p.purity.get(&FunctionId::new(1)).is_some_and(|i| i.no_free),
            "the caller of a freeing fn must not be nofree"
        );
    }

    /// A call to a proven-`nofree` native (its purity entry says so) keeps
    /// the caller `nofree`; an un-whitelisted native would taint it.
    #[test]
    fn test_nofree_caller_of_whitelisted_native_stays_nofree() {
        // f0 (native, whitelisted nofree), f1 calls f0.
        let mut f0 = HirFunction {
            id: FunctionId::new(0),
            name: "pure_native".into(),
            ..Default::default()
        };
        f0.is_native = true;
        let f1 = func(1, Some(0));
        let mut p = program_of(vec![f0, f1]);
        p.purity.insert(
            FunctionId::new(0),
            PurityInfo {
                memory_effect: MemoryEffect::None,
                no_free: true,
                no_sync: true,
            },
        );
        run(&mut p);
        assert!(
            p.purity.get(&FunctionId::new(1)).is_some_and(|i| i.no_free),
            "a call to a proven-nofree native must not taint the caller"
        );
    }

    /// A call to an un-whitelisted native (no purity entry) is opaque and
    /// taints the caller.
    #[test]
    fn test_nofree_caller_of_unknown_native_is_not_stamped() {
        let mut f0 = HirFunction {
            id: FunctionId::new(0),
            name: "opaque_native".into(),
            ..Default::default()
        };
        f0.is_native = true;
        let f1 = func(1, Some(0));
        let mut p = program_of(vec![f0, f1]);
        run(&mut p);
        assert!(
            !p.purity.get(&FunctionId::new(1)).is_some_and(|i| i.no_free),
            "an un-whitelisted native callee is opaque — the caller may free"
        );
    }

    fn bool_expr() -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            sp(),
            HirType::Bool,
            HirExprKind::BoolLiteral(true),
        )
    }

    fn free_stmt() -> HirStmt {
        HirStmt::new(
            HirStmtKind::Free(HirExpr::new(
                HirNodeId::new(0),
                sp(),
                HirType::I64,
                HirExprKind::IntLiteral(0),
            )),
            sp(),
        )
    }

    fn function_with(id: u32, body: Vec<HirStmt>) -> HirFunction {
        HirFunction {
            id: FunctionId::new(id),
            body: HirBlock::new(body, sp()),
            ..Default::default()
        }
    }

    fn is_nofree(p: &HirProgram, id: u32) -> bool {
        p.purity
            .get(&FunctionId::new(id))
            .is_some_and(|i| i.no_free)
    }

    /// An arena-using body resets its arena at every exit, which is a free the
    /// statements alone do not show.
    #[test]
    fn test_nofree_arena_using_body_is_not_stamped() {
        let mut f = function_with(0, vec![ret0()]);
        f.uses_arena = true;
        let mut p = program_of(vec![f]);
        run(&mut p);
        assert!(!is_nofree(&p, 0), "an arena reset at exit frees");
    }

    /// The free sits under an `if`: the scan must descend into nested blocks.
    #[test]
    fn test_nofree_free_nested_under_an_if_is_not_stamped() {
        let guarded = HirStmt::new(
            HirStmtKind::If(HirIfStmt {
                condition: bool_expr(),
                then_block: HirBlock::new(vec![free_stmt()], sp()),
                else_arm: None,
            }),
            sp(),
        );
        let mut p = program_of(vec![function_with(0, vec![guarded])]);
        run(&mut p);
        assert!(!is_nofree(&p, 0), "a free on one branch frees the body");
    }

    /// The taint climbs the call graph transitively: a caller of a caller of a
    /// freeing function is not `nofree` either.
    #[test]
    fn test_nofree_taint_climbs_two_call_levels() {
        let mut p = program_of(vec![
            function_with(0, vec![free_stmt()]),
            func(1, Some(0)),
            func(2, Some(1)),
        ]);
        run(&mut p);
        assert!(!is_nofree(&p, 1), "the direct caller must not be nofree");
        assert!(
            !is_nofree(&p, 2),
            "a caller two levels up must not be nofree"
        );
    }

    /// A freeing function taints its callers, not an unrelated function beside it.
    #[test]
    fn test_nofree_taint_stays_off_an_unrelated_function() {
        let mut p = program_of(vec![function_with(0, vec![free_stmt()]), func(1, None)]);
        run(&mut p);
        assert!(!is_nofree(&p, 0), "the freeing function is not nofree");
        assert!(
            is_nofree(&p, 1),
            "a function that calls nothing freeing is nofree"
        );
    }

    /// A placeholder operand for a statement whose payload only needs an expression.
    fn int_expr() -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            sp(),
            HirType::I64,
            HirExprKind::IntLiteral(0),
        )
    }

    /// An expression statement wrapping `kind`.
    fn expr_stmt(kind: HirExprKind) -> HirStmt {
        HirStmt::new(
            HirStmtKind::Expression(HirExpr::new(HirNodeId::new(0), sp(), HirType::I64, kind)),
            sp(),
        )
    }

    /// A call statement with no arguments to `target`.
    fn call_stmt(target: HirCallTarget) -> HirStmt {
        expr_stmt(HirExprKind::Call(HirCallExpr {
            target,
            args: vec![],
            callee_span: sp(),
            effect: Default::default(),
        }))
    }

    /// A body holding exactly `stmt`.
    fn body_with(stmt: HirStmt) -> HirFunction {
        function_with(0, vec![stmt])
    }

    /// Each statement kind that releases storage is a free the body performs
    /// itself; the statement-level list is enumerated, so a kind that drops out of
    /// it stamps a freeing body `nofree`.
    #[test]
    fn test_nofree_string_free_stmt_is_not_stamped() {
        let mut p = program_of(vec![body_with(HirStmt::new(
            HirStmtKind::StringFree(int_expr()),
            sp(),
        ))]);
        run(&mut p);
        assert!(!is_nofree(&p, 0), "an owned string release frees");
    }

    #[test]
    fn test_nofree_mutex_destroy_stmt_is_not_stamped() {
        let mut p = program_of(vec![body_with(HirStmt::new(
            HirStmtKind::MutexDestroy(int_expr()),
            sp(),
        ))]);
        run(&mut p);
        assert!(!is_nofree(&p, 0), "destroying a mutex registry entry frees");
    }

    #[test]
    fn test_nofree_drop_array_stmt_is_not_stamped() {
        let stmt = HirStmtKind::DropArray {
            ptr: int_expr(),
            has_header: true,
            free_size: None,
        };
        let mut p = program_of(vec![body_with(HirStmt::new(stmt, sp()))]);
        run(&mut p);
        assert!(!is_nofree(&p, 0), "releasing an array buffer frees");
    }

    #[test]
    fn test_nofree_drop_enum_payload_stmt_is_not_stamped() {
        let stmt = HirStmtKind::DropEnumPayload {
            local: LocalId::new(0),
            enum_ty: TypeId::new(1),
        };
        let mut p = program_of(vec![body_with(HirStmt::new(stmt, sp()))]);
        run(&mut p);
        assert!(!is_nofree(&p, 0), "an owned enum payload release frees");
    }

    #[test]
    fn test_nofree_stack_dtor_stmt_is_not_stamped() {
        let stmt = HirStmtKind::StackDtor {
            class: TypeId::new(1),
            ptr: int_expr(),
        };
        let mut p = program_of(vec![body_with(HirStmt::new(stmt, sp()))]);
        run(&mut p);
        assert!(
            !is_nofree(&p, 0),
            "a destructor may free the fields it owns"
        );
    }

    #[test]
    fn test_nofree_drop_owned_object_stmt_is_not_stamped() {
        let stmt = HirStmtKind::DropOwnedObject {
            class_id: None,
            ptr: int_expr(),
            nullable: false,
        };
        let mut p = program_of(vec![body_with(HirStmt::new(stmt, sp()))]);
        run(&mut p);
        assert!(!is_nofree(&p, 0), "a heap object teardown frees");
    }

    #[test]
    fn test_nofree_drop_trait_object_stmt_is_not_stamped() {
        let stmt = HirStmtKind::DropTraitObject {
            trait_id: TypeId::new(1),
            ptr: int_expr(),
            nullable: false,
        };
        let mut p = program_of(vec![body_with(HirStmt::new(stmt, sp()))]);
        run(&mut p);
        assert!(!is_nofree(&p, 0), "a trait-object teardown frees");
    }

    #[test]
    fn test_nofree_free_array_stmt_is_not_stamped() {
        let stmt = HirStmtKind::FreeArray {
            ptr: int_expr(),
            element_cleanup: ArrayElementCleanup::None,
        };
        let mut p = program_of(vec![body_with(HirStmt::new(stmt, sp()))]);
        run(&mut p);
        assert!(!is_nofree(&p, 0), "a per-slot array free frees");
    }

    #[test]
    fn test_nofree_reclaim_slot_stmt_is_not_stamped() {
        let stmt = HirStmtKind::ReclaimSlot {
            place: int_expr(),
            cleanup: ArrayElementCleanup::None,
        };
        let mut p = program_of(vec![body_with(HirStmt::new(stmt, sp()))]);
        run(&mut p);
        assert!(!is_nofree(&p, 0), "reclaiming an overwritten slot frees");
    }

    #[test]
    fn test_nofree_close_stdlib_handle_stmt_is_not_stamped() {
        let stmt = HirStmtKind::CloseStdlibHandle {
            handle: int_expr(),
            teardown: FunctionId::new(3),
        };
        let mut p = program_of(vec![body_with(HirStmt::new(stmt, sp()))]);
        run(&mut p);
        assert!(!is_nofree(&p, 0), "releasing a handle runs its teardown");
    }

    #[test]
    fn test_nofree_cancel_future_handle_stmt_is_not_stamped() {
        let stmt = HirStmtKind::CancelFutureHandle { handle: int_expr() };
        let mut p = program_of(vec![body_with(HirStmt::new(stmt, sp()))]);
        run(&mut p);
        assert!(!is_nofree(&p, 0), "cancelling a future releases its result");
    }

    /// Each expression kind that releases a refcount, or drives opaque code that
    /// frees, is a free the body performs itself.
    #[test]
    fn test_nofree_refcount_dec_expression_is_not_stamped() {
        let kind = HirExprKind::RefcountDec {
            class_id: None,
            inner: Box::new(int_expr()),
            atomicity: Default::default(),
            nullability: Default::default(),
            last_drop: Default::default(),
        };
        let mut p = program_of(vec![body_with(expr_stmt(kind))]);
        run(&mut p);
        assert!(!is_nofree(&p, 0), "a refcount decrement may free at zero");
    }

    #[test]
    fn test_nofree_share_owned_expression_is_not_stamped() {
        let kind = HirExprKind::ShareOwned(Box::new(int_expr()));
        let mut p = program_of(vec![body_with(expr_stmt(kind))]);
        run(&mut p);
        assert!(!is_nofree(&p, 0), "sharing an owned value frees its buffer");
    }

    #[test]
    fn test_nofree_weak_dec_expression_is_not_stamped() {
        let kind = HirExprKind::WeakDec(Box::new(int_expr()));
        let mut p = program_of(vec![body_with(expr_stmt(kind))]);
        run(&mut p);
        assert!(!is_nofree(&p, 0), "a weak release may free the block");
    }

    #[test]
    fn test_nofree_async_block_expression_is_not_stamped() {
        let kind = HirExprKind::AsyncBlock(Box::new(HirBlock::new(vec![], sp())));
        let mut p = program_of(vec![body_with(expr_stmt(kind))]);
        run(&mut p);
        assert!(!is_nofree(&p, 0), "an async block runs opaque code");
    }

    /// An unresolved call target is opaque to the graph, so the caller may free.
    #[test]
    fn test_nofree_indirect_call_is_not_stamped() {
        let target = HirCallTarget::Indirect(Box::new(int_expr()));
        let mut p = program_of(vec![body_with(call_stmt(target))]);
        run(&mut p);
        assert!(
            !is_nofree(&p, 0),
            "a call through a function value is opaque"
        );
    }

    #[test]
    fn test_nofree_trait_method_call_is_not_stamped() {
        let target = HirCallTarget::TraitMethod {
            trait_id: TypeId::new(1),
            method_index: 0,
        };
        let mut p = program_of(vec![body_with(call_stmt(target))]);
        run(&mut p);
        assert!(
            !is_nofree(&p, 0),
            "a trait dispatch may reach a freeing impl"
        );
    }

    /// An import is resolved outside this program, so its body is unknown and the
    /// caller may free through it.
    #[test]
    fn test_nofree_import_call_is_not_stamped() {
        let target = HirCallTarget::Import(ImportId::new(0));
        let mut p = program_of(vec![body_with(call_stmt(target))]);
        run(&mut p);
        assert!(!is_nofree(&p, 0), "an imported callee is opaque");
    }

    /// A native whose purity entry does not prove `no_free` taints its callers,
    /// the same as a native with no entry at all.
    #[test]
    fn test_nofree_caller_of_native_with_no_free_false_is_not_stamped() {
        let mut f0 = HirFunction {
            id: FunctionId::new(0),
            name: "may_free_native".into(),
            ..Default::default()
        };
        f0.is_native = true;
        let f1 = func(1, Some(0));
        let mut p = program_of(vec![f0, f1]);
        p.purity.insert(
            FunctionId::new(0),
            PurityInfo {
                memory_effect: MemoryEffect::None,
                no_free: false,
                no_sync: true,
            },
        );
        run(&mut p);
        assert!(
            !is_nofree(&p, 1),
            "a native that does not prove no_free frees"
        );
    }

    /// The scan descends into structured control flow, so a free under a `while`
    /// body still taints the function.
    #[test]
    fn test_nofree_free_under_a_while_body_is_not_stamped() {
        let looping = HirStmt::new(
            HirStmtKind::While(HirWhileStmt {
                condition: bool_expr(),
                body: HirBlock::new(vec![free_stmt()], sp()),
                bounds_prechecks: Vec::new(),
                meta: Default::default(),
            }),
            sp(),
        );
        let mut p = program_of(vec![body_with(looping)]);
        run(&mut p);
        assert!(!is_nofree(&p, 0), "a free inside a loop frees on some trip");
    }

    #[test]
    fn test_nofree_free_in_an_else_arm_is_not_stamped() {
        let branch = HirStmt::new(
            HirStmtKind::If(HirIfStmt {
                condition: bool_expr(),
                then_block: HirBlock::new(vec![], sp()),
                else_arm: Some(HirElse::Block(HirBlock::new(vec![free_stmt()], sp()))),
            }),
            sp(),
        );
        let mut p = program_of(vec![body_with(branch)]);
        run(&mut p);
        assert!(!is_nofree(&p, 0), "a free on the else branch frees");
    }

    #[test]
    fn test_nofree_free_under_a_defer_is_not_stamped() {
        let deferred = HirStmt::new(HirStmtKind::Defer(Box::new(free_stmt())), sp());
        let mut p = program_of(vec![body_with(deferred)]);
        run(&mut p);
        assert!(!is_nofree(&p, 0), "a deferred free still runs");
    }

    #[test]
    fn test_nofree_free_in_a_nested_block_statement_is_not_stamped() {
        let nested = HirStmt::new(
            HirStmtKind::Block(HirBlock::new(vec![free_stmt()], sp())),
            sp(),
        );
        let mut p = program_of(vec![body_with(nested)]);
        run(&mut p);
        assert!(!is_nofree(&p, 0), "a free in a nested block frees");
    }

    #[test]
    fn test_nofree_free_inside_a_block_expression_is_not_stamped() {
        let kind = HirExprKind::Block(Box::new(HirBlock::new(vec![free_stmt()], sp())));
        let mut p = program_of(vec![body_with(expr_stmt(kind))]);
        run(&mut p);
        assert!(!is_nofree(&p, 0), "a free inside a block expression frees");
    }

    /// The positive twin of the block-expression case: the walk descends into the
    /// block, finds no freeing node, and the function is still stamped.
    #[test]
    fn test_nofree_pure_block_expression_is_stamped() {
        let kind = HirExprKind::Block(Box::new(HirBlock::new(vec![ret0()], sp())));
        let mut p = program_of(vec![body_with(expr_stmt(kind))]);
        run(&mut p);
        assert!(is_nofree(&p, 0), "a block that frees nothing is nofree");
    }

    /// Recursion with no free anywhere is still nofree: the self-edge carries no
    /// taint, and the cycle must not be mistaken for one.
    #[test]
    fn test_nofree_self_recursive_pure_function_is_stamped() {
        let mut p = program_of(vec![func(0, Some(0))]);
        run(&mut p);
        assert!(is_nofree(&p, 0), "a self-call that frees nothing is nofree");
    }

    /// A free in one half of a mutually recursive pair taints both halves: each
    /// reaches the freeing body through the cycle.
    #[test]
    fn test_nofree_mutual_recursion_with_a_free_taints_both() {
        let f0 = function_with(
            0,
            vec![call_stmt(HirCallTarget::Function(FunctionId::new(1)))],
        );
        let f1 = function_with(
            1,
            vec![
                call_stmt(HirCallTarget::Function(FunctionId::new(0))),
                free_stmt(),
            ],
        );
        let mut p = program_of(vec![f0, f1]);
        run(&mut p);
        assert!(!is_nofree(&p, 0), "the caller in the cycle reaches a free");
        assert!(!is_nofree(&p, 1), "the freeing half is not nofree");
    }

    #[test]
    fn test_nofree_mutual_recursion_without_a_free_stamps_both() {
        let f0 = function_with(
            0,
            vec![call_stmt(HirCallTarget::Function(FunctionId::new(1)))],
        );
        let f1 = function_with(
            1,
            vec![call_stmt(HirCallTarget::Function(FunctionId::new(0)))],
        );
        let mut p = program_of(vec![f0, f1]);
        run(&mut p);
        assert!(is_nofree(&p, 0), "a cycle with no free is nofree");
        assert!(is_nofree(&p, 1), "a cycle with no free is nofree");
    }

    /// An arena-using callee frees at its exit, so a caller of it is not nofree
    /// even though the caller's own body is free of teardown statements.
    #[test]
    fn test_nofree_taint_climbs_from_an_arena_callee_to_its_caller() {
        let mut callee = function_with(0, vec![ret0()]);
        callee.uses_arena = true;
        let mut p = program_of(vec![callee, func(1, Some(0))]);
        run(&mut p);
        assert!(
            !is_nofree(&p, 1),
            "a caller of an arena-resetting callee frees"
        );
    }
}

//! Call-graph `nofree` classification — raises the LLVM `nofree`
//! attribute onto every user function whose execution provably frees no
//! memory the caller can observe, directly or through any transitive
//! callee.
//!
//! Entry: a whole [`HirProgram`] with [`super::purity`] and
//! [`super::arena_usage`] already run. Exit: `program.purity[f].no_free`
//! set `true` for every proven-`nofree` user function (the same field
//! [`super::purity`] fills for its strict body-local classification and
//! codegen reads through `functions::declare`'s `with_purity`).
//!
//! The verdict is computed here and **written through
//! [`super::purity::raise_no_free`]**, which is the purity table's only other
//! write window. Two derivations of one field are a design; two writers of one
//! field are a drift channel, and the difference is that this pass hands its
//! answer to the module that owns the table instead of reaching into it. That
//! door only ever raises — it never clears a field [`super::purity`] set — so
//! the two derivations compose in either order.
//!
//! ## What frees
//!
//! A function frees when its body carries any of:
//!
//! - a compiler-inserted teardown **statement** (`Free`, `FreeArray`,
//!   `ReclaimSlot`, `StringFree`, `MutexDestroy`, `StackDtor`,
//!   `DropOwnedObject`, `DropEnumPayload`, `DropArray`, `DropClosureEnv`) —
//!   enumerated exhaustively so a NEW freeing statement kind breaks the
//!   build until it is classified here;
//! - a refcount / ownership release **expression** (`RefcountDec` frees at
//!   zero, `ShareOwned` / `TryUnwrapShared` / `WeakDec` release a heap
//!   buffer) or a concurrency-driving expression (`Spawn` / `Await` /
//!   `AsyncBlock` / `AwaitTimeout` / `CoroCreate` / `JoinCreate`) that runs
//!   opaque user code;
//! - an arena allocation (`uses_arena`) — the function emits
//!   `axle_arena_reset_to_mark` at every exit, which recycles chunks;
//! - a call whose concrete callee is unknown (`TraitMethod` / `Indirect` /
//!   `Import`), or a call to a native FFI function not proven `nofree` by
//!   the [`super::purity`] whitelist.
//!
//! ## Safe direction
//!
//! Stamping `nofree` on a function that DOES free is a miscompile — LLVM
//! would then hoist a load across the freeing call, reading dangling
//! memory. So every unknown resolves to "may free": an unresolved callee,
//! an opaque call target, and an un-whitelisted native are all treated as
//! freeing. Missing a freeing operation only costs the optimisation
//! (a hoist LICM cannot perform), never correctness.
//!
//! Algorithmic shape mirrors [`super::may_throw`]: one body walk per
//! function collects the local-free seed predicate and the concrete
//! user-callee edges, then the taint is propagated up the inverse
//! (caller) call graph by [`axle_sema_kernel::dataflow::propagate`]. A
//! user function absent from the resulting may-free set is `nofree`.

use std::collections::HashSet;

use axle_hir::visitor::{walk_hir_block, walk_hir_expr, walk_hir_stmt, HirVisit};
use axle_hir::{FunctionId, HirExpr, HirExprKind, HirProgram, HirStmt, HirStmtKind};

use axle_hir_facts::call::from_hir::{self, TraitPolicy};
use axle_sema_kernel::dataflow;

use crate::hir_analyses::purity;

/// Raise `no_free` on every user function whose transitive callee set
/// never frees. Run once, after `purity` (whose native whitelist this
/// reads) and `arena_usage` (whose `uses_arena` flag this reads).
pub(crate) fn run(program: &mut HirProgram) {
    // Native functions the purity whitelist proved `nofree` (a faithful
    // libm op / string reader). Every other native callee is opaque — its
    // foreign body may free — so it taints its caller. Read the same
    // stamped fact codegen reads; no re-derivation (CONV-001).
    // One shared build. Slots stay opaque: this pass does not hold the
    // dispatch rows, and a vtable call it cannot expand must taint.
    let Ok(sites) = from_hir::build(program, TraitPolicy::Opaque) else {
        // No trustworthy edge, so nothing is proven free-free. Every function
        // keeps whatever `nofree` it already had: the direction that loses
        // hoisting, never soundness.
        return;
    };

    let mut seeds: Vec<u32> = Vec::new();
    for (node, f) in program.functions.iter().enumerate() {
        // A native body is foreign code. One proven `no_free` by its stamped
        // purity is safe; every other one may free, so it seeds the taint and
        // the edges carry it to every caller. Seeding here rather than
        // tainting at each call site is what lets the shared graph hold the
        // edge — the propagation reaches the same set either way.
        if f.is_native {
            if !program.purity.get(&f.id).is_some_and(|p| p.no_free) {
                seeds.push(node as u32);
            }
            continue;
        }

        // An arena-using body resets the arena at exit — a free.
        let mut scan = LocalFree {
            saw_free: f.uses_arena,
        };
        walk_hir_block(&mut scan, &f.body);

        // Every unresolved site taints, **including** a stdlib handle class'
        // constructor. Trusting a handle `_new` to be free-free — an earlier
        // carve-out did — would stamp its caller `nofree` on an unverified
        // property of foreign code: should any handle ctor ever free
        // internally, LLVM could hoist a load across it into a use-after-free
        // that `module.verify` cannot catch. The miss costs only a lost
        // `nofree`, never soundness. This is the opposite reading from
        // `may_throw`, which is why the graph reports the miss instead of
        // ruling on it.
        // `is_none_or` rather than `is_some_and`: a row this pass cannot
        // read is a row of call sites it has not classified, and answering
        // `false` there would report "no unresolved sites" off a failed
        // lookup. Unreachable — the rows are sized `program.functions.len()`
        // and `node` enumerates that vector — and the default still names its
        // direction, because losing a `nofree` and granting one are not
        // equally wrong.
        let unresolved = sites.unresolved.get(node).is_none_or(|e| !e.is_empty());
        if scan.saw_free || unresolved {
            seeds.push(node as u32);
        }
    }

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

/// The frees a body performs itself, independent of who it calls.
///
/// Seeded with `uses_arena` (an arena-using body resets the arena at exit) and
/// set by any freeing statement or expression. What its callees do is the
/// graph's business, not this walk's.
#[derive(Default)]
struct LocalFree {
    saw_free: bool,
}

impl HirVisit for LocalFree {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        match &stmt.kind {
            // Every compiler-inserted teardown frees, or runs a destructor
            // that frees owned fields. Enumerated (no `_`) so a NEW freeing
            // statement kind breaks the build until it is classified.
            HirStmtKind::Free(_)
            | HirStmtKind::FreeArray { .. }
            | HirStmtKind::ReclaimSlot { .. }
            | HirStmtKind::StringFree(_)
            | HirStmtKind::MutexDestroy(_)
            | HirStmtKind::CloseStdlibHandle { .. }
            | HirStmtKind::StackDtor { .. }
            | HirStmtKind::DropOwnedObject { .. }
            | HirStmtKind::DropEnumPayload { .. }
            | HirStmtKind::DropArray { .. }
            | HirStmtKind::DropClosureEnv { .. } => {
                self.saw_free = true;
            }
            // Non-freeing statements — `Synchronized` is a lock, not a free.
            // The descent below still scans their nested expressions and
            // blocks for freeing expressions and call edges.
            HirStmtKind::VariableDecl(_)
            | HirStmtKind::Expression(_)
            | HirStmtKind::Return(_)
            | HirStmtKind::If(_)
            | HirStmtKind::While(_)
            | HirStmtKind::DoWhile(_)
            | HirStmtKind::ForLoop(_)
            | HirStmtKind::ForOf(_)
            | HirStmtKind::Break
            | HirStmtKind::Continue
            | HirStmtKind::Throw(_)
            | HirStmtKind::TryCatch(_)
            | HirStmtKind::TryResources(_)
            | HirStmtKind::Synchronized(_)
            | HirStmtKind::Defer(_)
            | HirStmtKind::SuperCall(_)
            | HirStmtKind::Block(_)
            | HirStmtKind::ArrayFill(_)
            | HirStmtKind::ArrayCopy(_)
            | HirStmtKind::ArrayMove(_)
            | HirStmtKind::NestedItem(_)
            | HirStmtKind::Error => {}
        }
        walk_hir_stmt(self, stmt);
    }

    fn visit_expr(&mut self, expr: &HirExpr) {
        match &expr.kind {
            // A prefetch reads no value, writes nothing, allocates nothing and
            // runs no user code: there is nothing here to note. Its address
            // expression is reached by the descent like any other child.
            HirExprKind::Prefetch(_) => {}
            // Compiler-inserted refcount / ownership releases free at zero;
            // the concurrency-driving nodes run opaque user code that frees.
            // New free-driving expression kinds MUST be registered here — the
            // statement-level teardowns (the primary carriers) are caught
            // exhaustively in `visit_stmt`.
            HirExprKind::RefcountDec { .. }
            | HirExprKind::ShareOwned(_)
            | HirExprKind::TryUnwrapShared(_)
            | HirExprKind::WeakDec(_)
            | HirExprKind::Spawn(_)
            | HirExprKind::AsyncBlock(_)
            | HirExprKind::Await(_)
            | HirExprKind::AwaitTimeout(_)
            | HirExprKind::CoroCreate(_)
            | HirExprKind::JoinCreate(_) => {
                self.saw_free = true;
            }
            // A call frees nothing *here*: what its callee does travels along
            // the graph edge instead, so this walk stays body-local.
            HirExprKind::Call(_) => {}
            // Every remaining expression kind is non-freeing: reads, operators,
            // allocations (allocation is not a free), aggregate builders, the
            // strong/weak count bumps (`RefcountInc`/`Downgrade`/`UpgradeWeak` —
            // verified to emit no free), casts, and the closure forms.
            // Enumerated with NO wildcard so a NEW free-driving expression kind
            // breaks this build until it is classified here — the same guard the
            // exhaustive `visit_stmt` teardown match carries (a masked freeing
            // kind would stamp a caller `nofree` and let LLVM hoist a load
            // across the free: a UAF `module.verify` cannot catch).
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
            | HirExprKind::MallocArray(_)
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
            | HirExprKind::TaskIsAlive(_)
            | HirExprKind::FutureIsDone(_)
            | HirExprKind::Lambda(_)
            | HirExprKind::FnValue(_)
            | HirExprKind::Closure(_)
            | HirExprKind::EnvCapture(_)
            | HirExprKind::Error => {}
        }
        // `new Foo(args)` lowers to an allocation expression, not a
        // `Constructor` call — recover the ctor edge from the alloc's type.
        walk_hir_expr(self, expr);
    }
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir::analysis::{MemoryEffect, PurityInfo};
    use axle_hir::{
        HirBlock, HirCallExpr, HirCallTarget, HirExpr, HirExprKind, HirFunction, HirNodeId,
        HirStmt, HirStmtKind, HirType,
    };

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

    /// A body that carries a `free(x)` teardown is NOT `nofree`.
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
}

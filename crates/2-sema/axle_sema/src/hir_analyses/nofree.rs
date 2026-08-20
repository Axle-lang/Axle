//! Call-graph `nofree` classification — raises the LLVM `nofree`
//! attribute onto every user function whose execution provably frees no
//! memory the caller can observe, directly or through any transitive
//! callee.
//!
//! Entry: a whole [`HirProgram`] with [`super::purity`] and
//! [`super::arena_usage`] already run. Exit: `program.purity[f].no_free`
//! set `true` for every proven-`nofree` user function (the same field
//! [`super::purity`] fills for its strict body-local classification and
//! codegen reads in `functions::declare::apply_purity_attrs`). This pass
//! only ever *raises* `no_free` — it never clears one purity set, so the
//! two writers compose.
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

use axle_hir::naming::ctor_of;
use axle_hir::visitor::{walk_hir_block, walk_hir_expr, walk_hir_stmt, HirVisit};
use axle_hir::{
    FunctionId, HirCallTarget, HirExpr, HirExprKind, HirProgram, HirStmt, HirStmtKind, HirTypeDef,
    TypeId,
};
use std::collections::{HashMap, HashSet};

/// Raise `no_free` on every user function whose transitive callee set
/// never frees. Run once, after `purity` (whose native whitelist this
/// reads) and `arena_usage` (whose `uses_arena` flag this reads).
pub(crate) fn run(program: &mut HirProgram) {
    // Native functions the purity whitelist proved `nofree` (a faithful
    // libm op / string reader). Every other native callee is opaque — its
    // foreign body may free — so it taints its caller. Read the same
    // stamped fact codegen reads; no re-derivation (CONV-001).
    let nofree_natives: HashSet<FunctionId> = program
        .functions
        .iter()
        .filter(|f| f.is_native && program.purity.get(&f.id).is_some_and(|p| p.no_free))
        .map(|f| f.id)
        .collect();

    let ctor_lookup = build_ctor_lookup(program);

    // Seed set (functions that free something themselves) and the inverse
    // call edges the taint flows along (`callers[g]` = the functions that
    // call `g`), both keyed by `FunctionId.0` for the kernel worklist.
    let mut seeds: Vec<u32> = Vec::new();
    let mut callers: HashMap<u32, Vec<u32>> = HashMap::new();
    for f in program.iter_user_functions() {
        let mut scanner = FreeScanner {
            program,
            ctor_lookup: &ctor_lookup,
            nofree_natives: &nofree_natives,
            // An arena-using body resets the arena at exit — a free.
            local_free: f.uses_arena,
            callees: HashSet::new(),
        };
        walk_hir_block(&mut scanner, &f.body);
        if scanner.local_free {
            seeds.push(f.id.0);
        }
        for callee in scanner.callees {
            callers.entry(callee.0).or_default().push(f.id.0);
        }
    }

    let may_free = axle_sema_kernel::dataflow::propagate(seeds, |g| {
        callers.get(&g).cloned().unwrap_or_default()
    });

    // A user function the taint never reached frees nothing, directly or
    // transitively — raise `nofree`. `or_default` preserves any
    // `memory_effect` the purity pass already stamped.
    let nofree_ids: Vec<FunctionId> = program
        .iter_user_functions()
        .filter(|f| !may_free.contains(&f.id.0))
        .map(|f| f.id)
        .collect();
    for id in nofree_ids {
        program.purity.entry(id).or_default().no_free = true;
    }
}

/// Class `TypeId` → its ctor `FunctionId`, so a `new Foo` allocation edge
/// resolves in O(1). Mirrors `may_throw::compute` / `call_graph`.
fn build_ctor_lookup(program: &HirProgram) -> HashMap<TypeId, FunctionId> {
    let fn_by_name: HashMap<&str, FunctionId> = program
        .functions
        .iter()
        .map(|f| (f.name.as_str(), f.id))
        .collect();
    program
        .types
        .iter()
        .filter_map(|(class_id, def)| match def {
            HirTypeDef::Class { name, .. } | HirTypeDef::Exception { name, .. } => fn_by_name
                .get(ctor_of(name).as_str())
                .map(|ctor_fid| (*class_id, *ctor_fid)),
            HirTypeDef::Struct { .. }
            | HirTypeDef::Trait { .. }
            | HirTypeDef::Enum { .. }
            | HirTypeDef::Alias { .. } => None,
        })
        .collect()
}

/// One body walk collecting the local-free seed predicate and the concrete
/// user-callee edges. `local_free` is seeded with `uses_arena` and set true
/// by any freeing statement / expression / opaque or freeing callee.
struct FreeScanner<'a> {
    program: &'a HirProgram,
    ctor_lookup: &'a HashMap<TypeId, FunctionId>,
    nofree_natives: &'a HashSet<FunctionId>,
    local_free: bool,
    callees: HashSet<FunctionId>,
}

impl<'a> FreeScanner<'a> {
    /// Route a resolved callee: a proven-`nofree` native is safe; any other
    /// native is opaque and taints; a user callee is a propagation edge.
    fn record_callee(&mut self, fid: FunctionId) {
        match self.program.functions.get(fid.0 as usize) {
            Some(f) if f.is_native => {
                if !self.nofree_natives.contains(&fid) {
                    self.local_free = true;
                }
            }
            Some(_) => {
                self.callees.insert(fid);
            }
            // An id that resolves to no slot — unreachable post-sema, but
            // conservatively a possible free.
            None => self.local_free = true,
        }
    }

    /// Resolve a `new Foo(args)` allocation's ctor edge. A stdlib handle
    /// class' `_new` misses `ctor_lookup` (registered under the mangled
    /// symbol) and allocates without freeing, so the miss is not a taint;
    /// a genuinely unresolved ctor stays conservative.
    fn record_ctor_edge(&mut self, ty: TypeId) {
        match self.ctor_lookup.get(&ty) {
            Some(&ctor) => self.record_callee(ctor),
            // An unresolved ctor taints conservatively — including a stdlib
            // handle class whose `_new` is registered under a mangled symbol
            // `ctor_lookup` misses. Trusting a handle `_new` to be free-free
            // (an earlier carve-out did) would stamp its caller `nofree` on an
            // UNVERIFIED property of foreign code: should any handle ctor ever
            // free (an internal realloc/replace), LLVM could hoist a load
            // across it → UAF `module.verify` cannot catch. The miss costs only
            // a lost `nofree` (less hoisting), never soundness.
            None => self.local_free = true,
        }
    }

    fn record_call_target(&mut self, target: &HirCallTarget) {
        match target {
            HirCallTarget::Function(_) | HirCallTarget::Method { .. } => {
                match self.program.resolve_call_fid(target) {
                    Some(fid) => self.record_callee(fid),
                    None => self.local_free = true,
                }
            }
            HirCallTarget::Constructor(tid) => self.record_ctor_edge(*tid),
            // Opaque targets — the concrete callee's freeing behaviour is
            // unknown, so conservatively assume it frees.
            HirCallTarget::TraitMethod { .. }
            | HirCallTarget::Indirect(_)
            | HirCallTarget::Import(_) => self.local_free = true,
            // Compiler intrinsics never call the allocator's free path.
            HirCallTarget::Builtin(_) | HirCallTarget::VectorBuiltin { .. } => {}
        }
    }
}

impl<'a> HirVisit for FreeScanner<'a> {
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
                self.local_free = true;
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
                self.local_free = true;
            }
            HirExprKind::Call(call) => self.record_call_target(&call.target),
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
        if let Some(ty) = expr.allocation_ctor_type() {
            self.record_ctor_edge(ty);
        }
        walk_hir_expr(self, expr);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axle_diagnostics::Span;
    use axle_hir::{
        HirBlock, HirCallExpr, HirExpr, HirExprKind, HirFunction, HirNodeId, HirStmt, HirStmtKind,
        HirType,
    };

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
            axle_hir::analysis::PurityInfo {
                memory_effect: axle_hir::analysis::MemoryEffect::None,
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

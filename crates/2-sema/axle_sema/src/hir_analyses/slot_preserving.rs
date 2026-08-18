//! Which functions may run between a container probe and the write it feeds.
//!
//! # The question
//!
//! [`hir_passes::upsert_idiom`](crate::hir_passes::upsert_idiom) spends one
//! probe where the source spends two, and carries the slot index the probe
//! returned across two further calls:
//!
//! ```text
//! let __slot = m.<probe>(k);            // the index is taken here
//! let c      = m.<slot_read>(__slot, d);
//! …
//! m.<slot_write>(__slot, upd);          // and used here
//! ```
//!
//! That is sound exactly when nothing in between changes **which storage the
//! index designates**. A rehash reallocates the table and re-places every entry,
//! so an index taken before it addresses a different entry after it — or none.
//! The read is not a load of the wrong value, it is a write through a stale
//! index into a freed buffer.
//!
//! # What is proven
//!
//! A function is *slot-preserving* when no execution of it can change the
//! geometry of any container: every write it makes lands **inside an element**,
//! it allocates nothing, frees nothing, and calls nothing that is not itself
//! slot-preserving.
//!
//! | Operation | Verdict | Because |
//! |---|---|---|
//! | `self.values[i] = v` | preserving | writes an element; the buffer, its length and every other index are untouched |
//! | `self.entries[i].v = v` | preserving | writes *inside* an element — the array it sits in is not touched at all |
//! | `self.len = n` | disturbs | the scalar fields are the geometry — a load factor, a mask, a capacity |
//! | `self.values = …` | disturbs | replaces the buffer the index addresses |
//! | `*p = …` | disturbs | the target is whatever `p` points at, which may be a field |
//! | `new C(…)`, `malloc`, a concat | disturbs | allocation can rehash a container reached another way |
//! | a `free` / teardown statement | disturbs | releases a buffer an index may address |
//! | a call to a resolved body | inherits that body's verdict | |
//! | a call to a native, an import, a trait or an indirect target | disturbs | the body cannot be read, so nothing about it is proven |
//! | a builtin or a vector op | preserving | a compiler intrinsic reaches no user field |
//!
//! Everything not named preserving disturbs, so a variant added to
//! `HirStmtKind` / `HirExprKind` later costs a fusion rather than a stale slot.
//!
//! # Safe direction
//!
//! Claiming *preserving* for a function that rehashes is a write through a
//! dangling index — memory corruption with no diagnostic. Claiming *disturbs*
//! for one that does not costs one probe. So every unknown resolves to
//! "disturbs", and the answer is a lower bound on what is safe, never an upper
//! bound.
//!
//! # Shape
//!
//! One body walk per function collects the seed predicate and the concrete
//! callee edges; the taint is then propagated up the inverse (caller) call graph
//! by [`axle_sema_kernel::dataflow::propagate`], mirroring
//! [`super::nofree`]. A function the taint never reached is slot-preserving.
//!
//! Computed by its consumer at the moment of use rather than stamped on the
//! program: the answer is read once, by the pass that asked, and a fact that
//! never outlives its reader cannot go stale between the two.

use axle_hir::visitor::{walk_hir_block, walk_hir_expr, walk_hir_stmt, HirVisit};
use axle_hir::{
    FunctionId, HirCallTarget, HirExpr, HirExprKind, HirLValue, HirProgram, HirStmt, HirStmtKind,
};
use std::collections::{HashMap, HashSet};

/// Every function in `program` proven slot-preserving.
pub(crate) fn compute(program: &HirProgram) -> HashSet<FunctionId> {
    // Seeds (functions that disturb something themselves) and the inverse call
    // edges the taint flows along, keyed by `FunctionId.0` for the kernel
    // worklist.
    let mut seeds: Vec<u32> = Vec::new();
    let mut callers: HashMap<u32, Vec<u32>> = HashMap::new();
    for f in &program.functions {
        // A foreign body is not readable, so nothing about it is proven.
        if f.is_native {
            seeds.push(f.id.0);
            continue;
        }
        let mut scan = Scan {
            program,
            disturbs: false,
            callees: HashSet::new(),
        };
        walk_hir_block(&mut scan, &f.body);
        if scan.disturbs {
            seeds.push(f.id.0);
        }
        for callee in scan.callees {
            callers.entry(callee.0).or_default().push(f.id.0);
        }
    }

    let disturbs = axle_sema_kernel::dataflow::propagate(seeds, |g| {
        callers.get(&g).cloned().unwrap_or_default()
    });

    program
        .functions
        .iter()
        .map(|f| f.id)
        .filter(|id| !disturbs.contains(&id.0))
        .collect()
}

/// One body walk collecting the seed predicate and the concrete callee edges.
struct Scan<'a> {
    program: &'a HirProgram,
    disturbs: bool,
    callees: HashSet<FunctionId>,
}

impl Scan<'_> {
    /// Route a call: a readable body is an edge, everything else is a seed.
    fn call(&mut self, target: &HirCallTarget) {
        match target {
            HirCallTarget::Function(_) | HirCallTarget::Method { .. } => {
                match self.program.resolve_call_fid(target) {
                    Some(fid) => {
                        self.callees.insert(fid);
                    }
                    None => self.disturbs = true,
                }
            }
            // A constructor allocates, and the allocation expression that carries
            // it is refused below — named here so the target set stays exhaustive.
            HirCallTarget::Constructor(_)
            | HirCallTarget::TraitMethod { .. }
            | HirCallTarget::Indirect(_)
            | HirCallTarget::Import(_) => self.disturbs = true,
            HirCallTarget::Builtin(_) | HirCallTarget::VectorBuiltin { .. } => {}
        }
    }
}

impl HirVisit for Scan<'_> {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        if !stmt_is_preserving(&stmt.kind) {
            self.disturbs = true;
        }
        walk_hir_stmt(self, stmt);
    }

    fn visit_expr(&mut self, expr: &HirExpr) {
        match &expr.kind {
            HirExprKind::Call(c) => self.call(&c.target),
            other if !expr_is_preserving(other) => self.disturbs = true,
            _ => {}
        }
        walk_hir_expr(self, expr);
    }
}

/// Whether a statement kind computes and branches without touching geometry.
///
/// Exhaustive rather than a wildcard: a new statement kind must be classified
/// here, and the build says so.
fn stmt_is_preserving(kind: &HirStmtKind) -> bool {
    match kind {
        // Control flow and computation. Their children are walked, so a
        // disturbing operation inside a loop body is caught like any other.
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
        | HirStmtKind::Block(_) => true,
        // Every teardown releases a buffer an index may address. An unwinding
        // statement runs those teardowns on a path this walk does not follow,
        // and the remainder either moves array storage or is not a shape this
        // question was posed for.
        HirStmtKind::Throw(_)
        | HirStmtKind::TryCatch(_)
        | HirStmtKind::TryResources(_)
        | HirStmtKind::Synchronized(_)
        | HirStmtKind::Defer(_)
        | HirStmtKind::Free(_)
        | HirStmtKind::FreeArray { .. }
        | HirStmtKind::ReclaimSlot { .. }
        | HirStmtKind::StringFree(_)
        | HirStmtKind::MutexDestroy(_)
        | HirStmtKind::CloseStdlibHandle { .. }
        | HirStmtKind::StackDtor { .. }
        | HirStmtKind::DropOwnedObject { .. }
        | HirStmtKind::DropEnumPayload { .. }
        | HirStmtKind::DropArray { .. }
        | HirStmtKind::DropClosureEnv { .. }
        | HirStmtKind::SuperCall { .. }
        | HirStmtKind::ArrayFill { .. }
        | HirStmtKind::ArrayCopy { .. }
        | HirStmtKind::ArrayMove { .. }
        | HirStmtKind::NestedItem(_)
        | HirStmtKind::Error => false,
    }
}

/// Whether an expression kind reads, computes, or writes an element.
///
/// `Call` is decided by [`Scan::call`] instead — it is the one kind whose
/// verdict is another function's.
fn expr_is_preserving(kind: &HirExprKind) -> bool {
    match kind {
        HirExprKind::Assign(a) => writes_inside_an_element(&a.target),
        HirExprKind::Compound(c) => writes_inside_an_element(&c.target),
        HirExprKind::IncDec(i) => writes_inside_an_element(&i.target),
        // Reads and arithmetic. `Deref` reads through a pointer; writing through
        // one is the `Assign` case above.
        HirExprKind::IntLiteral(_)
        | HirExprKind::FloatLiteral(_)
        | HirExprKind::BoolLiteral(_)
        | HirExprKind::CharLiteral(_)
        | HirExprKind::NullLiteral
        | HirExprKind::Local(_)
        | HirExprKind::Param(_)
        | HirExprKind::Global(_)
        | HirExprKind::Field(_)
        | HirExprKind::SafeField(_)
        | HirExprKind::Index(_)
        | HirExprKind::ArrayLen(_)
        | HirExprKind::TupleAccess { .. }
        | HirExprKind::SelfExpr
        | HirExprKind::ArithBinary(_)
        | HirExprKind::CmpBinary(_)
        | HirExprKind::LogicBinary(_)
        | HirExprKind::BitBinary(_)
        | HirExprKind::Unary(_)
        | HirExprKind::Cast(_)
        | HirExprKind::TypeCheck(_)
        | HirExprKind::Ternary(_)
        | HirExprKind::NullCoalesce(_)
        | HirExprKind::Deref(_)
        | HirExprKind::Block(_) => true,
        // Decided elsewhere.
        HirExprKind::Call(_) => true,
        // Allocation, ownership transfer, concurrency, and the shapes that build
        // a value out of storage this walk would have to reason about.
        HirExprKind::StringLiteral(_)
        | HirExprKind::ScopedPath { .. }
        | HirExprKind::EnumCtor { .. }
        | HirExprKind::RangeBinary(_)
        | HirExprKind::StringConcat { .. }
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
        | HirExprKind::Match(_)
        | HirExprKind::MatchType(_)
        | HirExprKind::AddrOf(_)
        | HirExprKind::RefcountInc { .. }
        | HirExprKind::RefcountDec { .. }
        | HirExprKind::ShareOwned(_)
        | HirExprKind::TryUnwrapShared(_)
        | HirExprKind::Downgrade(_)
        | HirExprKind::UpgradeWeak(_)
        | HirExprKind::WeakDec(_)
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
        | HirExprKind::Error => false,
    }
}

/// Whether a write lands inside an element rather than on the container itself.
///
/// The distinction the whole analysis turns on, and it is a property of the
/// **whole access path**, not of its outermost step. Once the path has gone
/// through an index it is addressing storage *within* one element, and no write
/// there moves the array, changes its length, or disturbs any other index. A
/// path that reaches its root through fields alone is writing a field of the
/// container, which is exactly what the geometry is made of.
///
/// ```text
/// self.entries[i].v = v     Field ← Index ← Field ← Self   an index is crossed  → preserving
/// self.values[i]   = v      Index ← Field ← Self           an index is crossed  → preserving
/// self.len         = n      Field ← Self                   fields only          → disturbs
/// ```
///
/// Reading only the outermost step is what a struct-of-arrays container makes
/// wrong: `stdlib_class::instantiate::fuse_entries` folds `keys : K[]` and
/// `values : V[]` into one `entries : Entry[]` whenever both are scalars, and
/// the element write that was `values[i] = v` becomes `entries[i].v = v`. Same
/// store, same guarantee, one step deeper.
fn writes_inside_an_element(target: &HirLValue) -> bool {
    match target {
        // A whole local or parameter is not the container's storage at all.
        HirLValue::Local(_) | HirLValue::Param(_) => true,
        HirLValue::Index { .. } => true,
        HirLValue::Field { receiver, .. } => reaches_root_through_an_index(receiver),
        // The path a pointer took to get here is not in the HIR, so the write is
        // wherever it points — a field, for all this walk knows.
        HirLValue::Deref(_) | HirLValue::Error => false,
    }
}

/// Whether the access path `expr` denotes crosses an index before its root.
///
/// Walks only the *spine* — the receiver of each field or index step. The index
/// expression itself is a value read, not part of the path being addressed, and
/// it is walked elsewhere for the parameters it names.
fn reaches_root_through_an_index(expr: &HirExpr) -> bool {
    match &expr.kind {
        HirExprKind::Index(_) => true,
        HirExprKind::Field(f) => reaches_root_through_an_index(&f.receiver),
        HirExprKind::SafeField(f) => reaches_root_through_an_index(&f.receiver),
        HirExprKind::TupleAccess { base, .. } => reaches_root_through_an_index(base),
        // A root, or a shape this walk does not model as a path: either way no
        // index was crossed on the way here.
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axle_diagnostics::Span;
    use axle_hir::{HirAssignExpr, HirBlock, HirCallExpr, HirFunction, HirNodeId, HirType, TypeId};

    fn sp() -> Span {
        Span::dummy()
    }

    fn ex(kind: HirExprKind) -> HirExpr {
        HirExpr::new(HirNodeId::new(0), sp(), HirType::I64, kind)
    }

    fn self_expr() -> HirExpr {
        ex(HirExprKind::SelfExpr)
    }

    fn assign(target: HirLValue) -> HirStmt {
        let e = ex(HirExprKind::Assign(HirAssignExpr {
            target,
            value: Box::new(ex(HirExprKind::IntLiteral(1))),
        }));
        HirStmt::new(HirStmtKind::Expression(e), sp())
    }

    /// `self.field#0 = 1` — the shape that moves geometry.
    fn field_store() -> HirStmt {
        assign(HirLValue::Field {
            receiver: Box::new(self_expr()),
            index: 0,
            origin: TypeId::new(1),
        })
    }

    /// `self.field#0[0] = 1` — the shape `__setValueAt` is.
    fn element_store() -> HirStmt {
        assign(HirLValue::Index {
            receiver: Box::new(ex(HirExprKind::Field(axle_hir::HirFieldExpr {
                receiver: Box::new(self_expr()),
                index: 0,
                origin: TypeId::new(1),
                load_attrs: Default::default(),
            }))),
            idx: Box::new(ex(HirExprKind::IntLiteral(0))),
            idx_signedness: Default::default(),
            check: Default::default(),
            len_source: Default::default(),
        })
    }

    fn call_stmt(callee: u32) -> HirStmt {
        let e = ex(HirExprKind::Call(HirCallExpr {
            target: HirCallTarget::Function(FunctionId::new(callee)),
            args: vec![],
            callee_span: sp(),
            effect: Default::default(),
        }));
        HirStmt::new(HirStmtKind::Expression(e), sp())
    }

    fn func(id: u32, stmts: Vec<HirStmt>) -> HirFunction {
        HirFunction {
            id: FunctionId::new(id),
            body: HirBlock::new(stmts, sp()),
            ..Default::default()
        }
    }

    fn program_of(funcs: Vec<HirFunction>) -> HirProgram {
        let mut p = HirProgram::default();
        p.functions = funcs;
        p
    }

    fn preserves(p: &HirProgram, id: u32) -> bool {
        compute(p).contains(&FunctionId::new(id))
    }

    /// The distinction the analysis exists to draw, asserted on one program so a
    /// classification that collapsed the two would fail rather than half-pass.
    #[test]
    fn test_slot_preserving_separates_an_element_store_from_a_field_store() {
        let p = program_of(vec![
            func(0, vec![element_store()]),
            func(1, vec![field_store()]),
        ]);
        assert!(
            preserves(&p, 0),
            "`self.f[i] = v` writes an element: every index still addresses what it did"
        );
        assert!(
            !preserves(&p, 1),
            "`self.f = v` replaces the storage an index addresses"
        );
    }

    /// A body that computes and returns disturbs nothing — the non-vacuity half
    /// of every refusal below.
    #[test]
    fn test_slot_preserving_an_empty_body_is_preserving() {
        let p = program_of(vec![func(0, vec![])]);
        assert!(preserves(&p, 0));
    }

    /// The verdict is transitive: calling a body that moves geometry moves it.
    #[test]
    fn test_slot_preserving_a_caller_of_a_disturbing_body_disturbs() {
        let p = program_of(vec![
            func(0, vec![call_stmt(1)]),
            func(1, vec![call_stmt(2)]),
            func(2, vec![field_store()]),
        ]);
        assert!(!preserves(&p, 0), "the taint must reach two edges up");
        assert!(!preserves(&p, 1));
        assert!(!preserves(&p, 2));
    }

    /// And a call is not a refusal in itself, or the transitive answer above
    /// would hold for a reason that has nothing to do with what was called.
    #[test]
    fn test_slot_preserving_a_caller_of_a_preserving_body_is_preserving() {
        let p = program_of(vec![
            func(0, vec![call_stmt(1)]),
            func(1, vec![element_store()]),
        ]);
        assert!(preserves(&p, 0));
        assert!(preserves(&p, 1));
    }

    /// A foreign body cannot be read, so nothing about it is proven.
    #[test]
    fn test_slot_preserving_a_native_callee_disturbs() {
        let mut native = func(1, vec![]);
        native.is_native = true;
        let p = program_of(vec![func(0, vec![call_stmt(1)]), native]);
        assert!(!preserves(&p, 1), "an unreadable body proves nothing");
        assert!(!preserves(&p, 0), "and its caller inherits that");
    }

    /// A cycle among preserving bodies terminates and stays preserving; a cycle
    /// that reaches a field store taints every member.
    #[test]
    fn test_slot_preserving_handles_a_call_cycle() {
        let clean = program_of(vec![
            func(0, vec![call_stmt(1)]),
            func(1, vec![call_stmt(0)]),
        ]);
        assert!(preserves(&clean, 0) && preserves(&clean, 1));

        let dirty = program_of(vec![
            func(0, vec![call_stmt(1)]),
            func(1, vec![call_stmt(0), field_store()]),
        ]);
        assert!(!preserves(&dirty, 0) && !preserves(&dirty, 1));
    }

    /// Allocation can rehash a container reached another way, so it disturbs
    /// even with no field store anywhere in the body.
    #[test]
    fn test_slot_preserving_an_allocation_disturbs() {
        let alloc = HirStmt::new(
            HirStmtKind::Expression(ex(HirExprKind::StringConcat {
                parts: vec![ex(HirExprKind::IntLiteral(0))],
            })),
            sp(),
        );
        let p = program_of(vec![func(0, vec![alloc])]);
        assert!(!preserves(&p, 0));
    }
}

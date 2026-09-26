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

use std::collections::{HashMap, HashSet};

use axle_hir::visitor::{walk_hir_block, walk_hir_expr, walk_hir_stmt, HirVisit};
use axle_hir::{
    FunctionId, HirCallTarget, HirExpr, HirExprKind, HirLValue, HirProgram, HirStmt, HirStmtKind,
};

use axle_sema_kernel::dataflow;

/// Every function in `program` proven slot-preserving.
pub(super) fn compute(program: &HirProgram) -> HashSet<FunctionId> {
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

    let disturbs = dataflow::propagate(seeds, |g| callers.get(&g).cloned().unwrap_or_default());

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
                // Resolved *and* present. `resolve_call_fid` hands back a
                // `Function(id)` without checking the id names anything, so an
                // edge to a dangling one would leave the taint with nowhere to
                // start from and read as a clean callee.
                match self
                    .program
                    .resolve_call_fid(target)
                    .filter(|fid| (fid.0 as usize) < self.program.functions.len())
                {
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
        // Moves a cache line, never storage: every index still addresses
        // what it addressed.
        HirExprKind::Prefetch(_) => true,
        HirExprKind::Assign(a) => writes_inside_an_element(&a.target),
        HirExprKind::Compound(c) => writes_inside_an_element(&c.target),
        HirExprKind::IncDec(i) => writes_inside_an_element(&i.target),
        // Reads and arithmetic. `Deref` reads through a pointer; writing through
        // one is the `Assign` case above.
        HirExprKind::IntLiteral(_)
        | HirExprKind::LayoutQuery(_)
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
    use axle_diagnostics::Span;
    use axle_hir::{
        AccessBytes, ArithOp, BuiltinId, CastKind, CompoundOp, HirAssignExpr, HirBlock,
        HirCallExpr, HirFunction, HirNodeId, HirType, IncDecOp, LocalId, ParamId, StringId, TypeId,
    };

    use super::*;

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
            bytes: AccessBytes::default(),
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
                bytes: AccessBytes::default(),
            }))),
            idx: Box::new(ex(HirExprKind::IntLiteral(0))),
            idx_signedness: Default::default(),
            check: Default::default(),
            len_source: Default::default(),
            bytes: AccessBytes::default(),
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

    /// `<recv>.field#<i>` as an expression — one step of an access path.
    fn field_of(recv: HirExpr, i: u32) -> HirExpr {
        ex(HirExprKind::Field(axle_hir::HirFieldExpr {
            receiver: Box::new(recv),
            index: i,
            origin: TypeId::new(1),
            load_attrs: Default::default(),
            bytes: AccessBytes::default(),
        }))
    }

    /// `<recv>[<idx>]` as an expression.
    fn index_of(recv: HirExpr, idx: HirExpr) -> HirExpr {
        ex(HirExprKind::Index(axle_hir::HirIndexExpr {
            receiver: Box::new(recv),
            idx: Box::new(idx),
            idx_signedness: Default::default(),
            check: Default::default(),
            len_source: Default::default(),
            bytes: AccessBytes::default(),
        }))
    }

    fn int(n: i128) -> HirExpr {
        ex(HirExprKind::IntLiteral(n))
    }

    /// `<recv>.field#<i>` as a write target.
    fn field_lv(recv: HirExpr, i: u32) -> HirLValue {
        HirLValue::Field {
            receiver: Box::new(recv),
            index: i,
            origin: TypeId::new(1),
            bytes: AccessBytes::default(),
        }
    }

    /// `<recv>[<idx>]` as a write target.
    fn index_lv(recv: HirExpr, idx: HirExpr) -> HirLValue {
        HirLValue::Index {
            receiver: Box::new(recv),
            idx: Box::new(idx),
            idx_signedness: Default::default(),
            check: Default::default(),
            len_source: Default::default(),
            bytes: AccessBytes::default(),
        }
    }

    /// Whether a body holding exactly this one write is slot-preserving.
    fn write_preserves(target: HirLValue) -> bool {
        let p = program_of(vec![func(0, vec![assign(target)])]);
        preserves(&p, 0)
    }

    /// Whether a body holding exactly this one statement is slot-preserving.
    fn stmt_preserves(stmt: HirStmt) -> bool {
        let p = program_of(vec![func(0, vec![stmt])]);
        preserves(&p, 0)
    }

    /// Whether a body evaluating exactly this one expression is slot-preserving.
    fn expr_preserves(kind: HirExprKind) -> bool {
        stmt_preserves(HirStmt::new(HirStmtKind::Expression(ex(kind)), sp()))
    }

    /// The receiver every path below starts from: `self.field#0`, the container's
    /// array field.
    fn arr() -> HirExpr {
        field_of(self_expr(), 0)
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

    // ───────────────────────────────────────────────────────────────────────
    // The write path. Every scenario is the same question — does this store
    // move the storage a taken index designates — asked of a different shape.
    // ───────────────────────────────────────────────────────────────────────

    /// A whole local is not the container's storage.
    #[test]
    fn test_slot_preserving_a_write_to_a_local_preserves() {
        assert!(write_preserves(HirLValue::Local(LocalId::new(0))));
    }

    /// Nor is a parameter.
    #[test]
    fn test_slot_preserving_a_write_to_a_param_preserves() {
        assert!(write_preserves(HirLValue::Param(ParamId::new(1))));
    }

    /// `self.f = v` replaces the buffer an index addresses.
    #[test]
    fn test_slot_preserving_a_write_to_a_field_of_self_disturbs() {
        assert!(!write_preserves(field_lv(self_expr(), 0)));
    }

    /// `self.f[i] = v` — the classic element store.
    #[test]
    fn test_slot_preserving_a_write_to_an_element_preserves() {
        assert!(write_preserves(index_lv(arr(), int(0))));
    }

    /// `self.f[i].g = v` — a field step **under** an index. The shape
    /// `fuse_entries` produces, and the one a last-step reading calls a field
    /// store.
    #[test]
    fn test_slot_preserving_a_field_write_under_an_index_preserves() {
        assert!(write_preserves(field_lv(index_of(arr(), int(0)), 1)));
    }

    /// `self.a.b = v` — two field steps, no index. Still the container's own
    /// storage, however deep.
    #[test]
    fn test_slot_preserving_a_field_write_under_a_field_disturbs() {
        assert!(!write_preserves(field_lv(field_of(self_expr(), 0), 1)));
    }

    /// `self.a.b[i] = v` — the index is the last step and the path above it is
    /// all fields.
    #[test]
    fn test_slot_preserving_an_element_write_under_two_fields_preserves() {
        assert!(write_preserves(index_lv(
            field_of(field_of(self_expr(), 0), 1),
            int(0)
        )));
    }

    /// `self.f[i].g.h = v` — two field steps under one index. The index is what
    /// settles it, however far below it the write lands.
    #[test]
    fn test_slot_preserving_two_field_steps_under_an_index_preserve() {
        assert!(write_preserves(field_lv(
            field_of(index_of(arr(), int(0)), 1),
            2
        )));
    }

    /// `self.f[i][j] = v` — an element of an element.
    #[test]
    fn test_slot_preserving_a_nested_element_write_preserves() {
        assert!(write_preserves(index_lv(index_of(arr(), int(0)), int(1))));
    }

    /// `*p = v` — the HIR does not record what `p` points at, so it may be a
    /// field.
    #[test]
    fn test_slot_preserving_a_write_through_a_pointer_disturbs() {
        assert!(!write_preserves(HirLValue::Deref(Box::new(self_expr()))));
    }

    /// An error lvalue proves nothing about where it would have written.
    #[test]
    fn test_slot_preserving_an_error_lvalue_disturbs() {
        assert!(!write_preserves(HirLValue::Error));
    }

    /// **The adversarial one.** `self.len = arr[i]` reads an element on the
    /// right-hand side and writes a field on the left. The index is in the
    /// *value*, not in the path being addressed, so a rule that asked "does an
    /// index appear anywhere" would admit a store that moves the geometry.
    #[test]
    fn test_slot_preserving_an_index_in_the_value_does_not_excuse_a_field_write() {
        let e = ex(HirExprKind::Assign(HirAssignExpr {
            target: field_lv(self_expr(), 0),
            value: Box::new(index_of(arr(), int(0))),
        }));
        assert!(
            !stmt_preserves(HirStmt::new(HirStmtKind::Expression(e), sp())),
            "the index sits in the value; the write still lands on a field"
        );
    }

    /// And the mirror: an index expression that itself indexes something else
    /// (`self.f[self.g[j]] = v`) is still an element write.
    #[test]
    fn test_slot_preserving_an_index_computed_from_an_element_still_preserves() {
        let inner = index_of(field_of(self_expr(), 1), int(0));
        assert!(write_preserves(index_lv(arr(), inner)));
    }

    // ── the same path question, asked of the other two write forms ──────────

    /// `self.len += 1` is a write to a field, compound or not.
    #[test]
    fn test_slot_preserving_a_compound_write_to_a_field_disturbs() {
        let e = ex(HirExprKind::Compound(axle_hir::HirCompoundExpr {
            op: CompoundOp::Arith(ArithOp::Add),
            target: field_lv(self_expr(), 0),
            value: Box::new(int(1)),
        }));
        assert!(!stmt_preserves(HirStmt::new(
            HirStmtKind::Expression(e),
            sp()
        )));
    }

    /// `self.f[i].v += 1` is a write inside an element, compound or not.
    #[test]
    fn test_slot_preserving_a_compound_write_under_an_index_preserves() {
        let e = ex(HirExprKind::Compound(axle_hir::HirCompoundExpr {
            op: CompoundOp::Arith(ArithOp::Add),
            target: field_lv(index_of(arr(), int(0)), 1),
            value: Box::new(int(1)),
        }));
        assert!(stmt_preserves(HirStmt::new(
            HirStmtKind::Expression(e),
            sp()
        )));
    }

    /// `self.len++` — the third write form, same answer.
    #[test]
    fn test_slot_preserving_an_incdec_on_a_field_disturbs() {
        let e = ex(HirExprKind::IncDec(axle_hir::HirIncDecExpr {
            target: field_lv(self_expr(), 0),
            op: IncDecOp::PostInc,
        }));
        assert!(!stmt_preserves(HirStmt::new(
            HirStmtKind::Expression(e),
            sp()
        )));
    }

    /// `self.f[i].v++`.
    #[test]
    fn test_slot_preserving_an_incdec_under_an_index_preserves() {
        let e = ex(HirExprKind::IncDec(axle_hir::HirIncDecExpr {
            target: field_lv(index_of(arr(), int(0)), 1),
            op: IncDecOp::PreDec,
        }));
        assert!(stmt_preserves(HirStmt::new(
            HirStmtKind::Expression(e),
            sp()
        )));
    }

    // ───────────────────────────────────────────────────────────────────────
    // Statements. A disturbing operation must be caught wherever it sits, and
    // the control-flow shapes must not be disturbing in themselves.
    // ───────────────────────────────────────────────────────────────────────

    /// A field store buried in a loop body is still a field store.
    #[test]
    fn test_slot_preserving_a_field_store_inside_a_loop_disturbs() {
        let body = HirBlock::new(vec![assign(field_lv(self_expr(), 0))], sp());
        let w = HirStmt::new(
            HirStmtKind::While(axle_hir::HirWhileStmt {
                condition: ex(HirExprKind::BoolLiteral(true)),
                body,
                bounds_prechecks: Vec::new(),
                meta: Default::default(),
            }),
            sp(),
        );
        assert!(!stmt_preserves(w));
    }

    /// And a loop whose body only writes elements is not disturbing for being a
    /// loop — otherwise the test above would pass for the wrong reason.
    #[test]
    fn test_slot_preserving_a_loop_over_element_writes_preserves() {
        let body = HirBlock::new(vec![assign(index_lv(arr(), int(0)))], sp());
        let w = HirStmt::new(
            HirStmtKind::While(axle_hir::HirWhileStmt {
                condition: ex(HirExprKind::BoolLiteral(true)),
                body,
                bounds_prechecks: Vec::new(),
                meta: Default::default(),
            }),
            sp(),
        );
        assert!(stmt_preserves(w));
    }

    /// A `return` computes and leaves; it moves nothing.
    #[test]
    fn test_slot_preserving_a_return_preserves() {
        assert!(stmt_preserves(HirStmt::new(
            HirStmtKind::Return(Some(int(0))),
            sp()
        )));
    }

    /// `break` / `continue` are pure control flow.
    #[test]
    fn test_slot_preserving_break_and_continue_preserve() {
        assert!(stmt_preserves(HirStmt::new(HirStmtKind::Break, sp())));
        assert!(stmt_preserves(HirStmt::new(HirStmtKind::Continue, sp())));
    }

    /// A nested block is transparent, and what it holds is not.
    #[test]
    fn test_slot_preserving_a_block_is_transparent_to_what_it_holds() {
        let clean = HirStmt::new(
            HirStmtKind::Block(HirBlock::new(vec![assign(index_lv(arr(), int(0)))], sp())),
            sp(),
        );
        assert!(stmt_preserves(clean));
        let dirty = HirStmt::new(
            HirStmtKind::Block(HirBlock::new(vec![assign(field_lv(self_expr(), 0))], sp())),
            sp(),
        );
        assert!(!stmt_preserves(dirty));
    }

    /// A `throw` unwinds, and the teardowns it runs on the way out are not on
    /// this walk.
    #[test]
    fn test_slot_preserving_a_throw_disturbs() {
        let t = HirStmt::new(
            HirStmtKind::Throw(axle_hir::HirThrowStmt {
                value: int(0),
                thrown_class: None,
                value_owned: false,
            }),
            sp(),
        );
        assert!(!stmt_preserves(t));
    }

    /// A teardown statement releases a buffer an index may address.
    #[test]
    fn test_slot_preserving_a_free_statement_disturbs() {
        let f = HirStmt::new(HirStmtKind::Free(self_expr()), sp());
        assert!(!stmt_preserves(f));
    }

    /// A `defer` runs its statement on a path this walk does not follow.
    #[test]
    fn test_slot_preserving_a_defer_disturbs() {
        let d = HirStmt::new(
            HirStmtKind::Defer(Box::new(HirStmt::new(
                HirStmtKind::Expression(int(0)),
                sp(),
            ))),
            sp(),
        );
        assert!(!stmt_preserves(d));
    }

    // ───────────────────────────────────────────────────────────────────────
    // Expressions. Reads and arithmetic must not disturb, or nothing would ever
    // be preserving; allocation and ownership transfer must.
    // ───────────────────────────────────────────────────────────────────────

    /// Every leaf a body computes from.
    #[test]
    fn test_slot_preserving_literals_and_reads_preserve() {
        for kind in [
            HirExprKind::IntLiteral(1),
            HirExprKind::BoolLiteral(true),
            HirExprKind::CharLiteral('a'),
            HirExprKind::NullLiteral,
            HirExprKind::SelfExpr,
            HirExprKind::Local(LocalId::new(0)),
            HirExprKind::Param(ParamId::new(0)),
        ] {
            assert!(expr_preserves(kind.clone()), "{kind:?} must preserve");
        }
    }

    /// Reading a field, an element, or a length changes nothing.
    #[test]
    fn test_slot_preserving_reading_a_path_preserves() {
        assert!(expr_preserves(field_of(self_expr(), 0).kind));
        assert!(expr_preserves(index_of(arr(), int(0)).kind));
        assert!(expr_preserves(HirExprKind::ArrayLen(
            axle_hir::HirArrayLen {
                receiver: Box::new(arr()),
                len_source: Default::default(),
            }
        )));
    }

    /// Arithmetic over reads is the body of every probe.
    #[test]
    fn test_slot_preserving_arithmetic_preserves() {
        let a = ex(HirExprKind::ArithBinary(axle_hir::HirArithBinary {
            op: ArithOp::Add,
            lhs: Box::new(int(1)),
            rhs: Box::new(int(2)),
            unified_ty: HirType::I64,
            div: Default::default(),
            signedness: Default::default(),
            exactness: Default::default(),
        }));
        assert!(expr_preserves(a.kind));
    }

    /// A cast computes from its operand.
    #[test]
    fn test_slot_preserving_a_cast_preserves() {
        let c = ex(HirExprKind::Cast(axle_hir::HirCastExpr {
            expr: Box::new(int(1)),
            to: HirType::I32,
            kind: CastKind::IntTruncation,
            narrowing_fit: Default::default(),
            signedness: Default::default(),
        }));
        assert!(expr_preserves(c.kind));
    }

    /// Reading *through* a pointer is not writing through one.
    #[test]
    fn test_slot_preserving_a_deref_read_preserves() {
        assert!(expr_preserves(HirExprKind::Deref(Box::new(self_expr()))));
    }

    /// A string literal materialises a buffer.
    #[test]
    fn test_slot_preserving_a_string_literal_disturbs() {
        assert!(!expr_preserves(HirExprKind::StringLiteral(StringId::new(
            0
        ))));
    }

    /// A concat allocates, and an allocation can rehash a container reached
    /// another way.
    #[test]
    fn test_slot_preserving_a_concat_disturbs() {
        assert!(!expr_preserves(HirExprKind::StringConcat {
            parts: vec![int(0)],
        }));
    }

    /// A refcount release can run a destructor.
    #[test]
    fn test_slot_preserving_a_refcount_release_disturbs() {
        assert!(!expr_preserves(HirExprKind::RefcountDec {
            nullability: Default::default(),
            class_id: None,
            inner: Box::new(self_expr()),
            atomicity: Default::default(),
        }));
    }

    /// An allocation buried inside an otherwise clean expression is still
    /// reached — the walk descends, it does not only look at the top.
    #[test]
    fn test_slot_preserving_an_allocation_nested_in_a_read_is_reached() {
        let nested = ex(HirExprKind::ArithBinary(axle_hir::HirArithBinary {
            op: ArithOp::Add,
            lhs: Box::new(int(1)),
            rhs: Box::new(ex(HirExprKind::StringConcat {
                parts: vec![int(0)],
            })),
            unified_ty: HirType::I64,
            div: Default::default(),
            signedness: Default::default(),
            exactness: Default::default(),
        }));
        assert!(!expr_preserves(nested.kind));
    }

    // ───────────────────────────────────────────────────────────────────────
    // Call targets. Each answers for a different reason.
    // ───────────────────────────────────────────────────────────────────────

    fn call_to(target: HirCallTarget) -> HirStmt {
        let e = ex(HirExprKind::Call(HirCallExpr {
            target,
            args: vec![],
            callee_span: sp(),
            effect: Default::default(),
        }));
        HirStmt::new(HirStmtKind::Expression(e), sp())
    }

    /// A compiler intrinsic reaches no user field.
    #[test]
    fn test_slot_preserving_a_builtin_call_preserves() {
        assert!(stmt_preserves(call_to(HirCallTarget::Builtin(
            BuiltinId::new(0)
        ))));
    }

    /// A constructor allocates.
    #[test]
    fn test_slot_preserving_a_constructor_call_disturbs() {
        assert!(!stmt_preserves(call_to(HirCallTarget::Constructor(
            TypeId::new(1)
        ))));
    }

    /// A trait dispatch names no single body.
    #[test]
    fn test_slot_preserving_a_trait_call_disturbs() {
        assert!(!stmt_preserves(call_to(HirCallTarget::TraitMethod {
            trait_id: TypeId::new(1),
            method_index: 0,
        })));
    }

    /// An indirect call names none either.
    #[test]
    fn test_slot_preserving_an_indirect_call_disturbs() {
        assert!(!stmt_preserves(call_to(HirCallTarget::Indirect(Box::new(
            self_expr()
        )))));
    }

    /// A call to a function id that resolves to nothing proves nothing.
    #[test]
    fn test_slot_preserving_an_unresolvable_callee_disturbs() {
        let p = program_of(vec![func(0, vec![call_stmt(99)])]);
        assert!(!preserves(&p, 0));
    }

    // ───────────────────────────────────────────────────────────────────────
    // Propagation. The taint must reach exactly as far as the call graph does.
    // ───────────────────────────────────────────────────────────────────────

    /// Three edges deep, so a propagation that stopped at one hop would show.
    #[test]
    fn test_slot_preserving_the_taint_climbs_a_three_edge_chain() {
        let p = program_of(vec![
            func(0, vec![call_stmt(1)]),
            func(1, vec![call_stmt(2)]),
            func(2, vec![call_stmt(3)]),
            func(3, vec![assign(field_lv(self_expr(), 0))]),
        ]);
        for id in 0..4 {
            assert!(!preserves(&p, id), "fn {id} must inherit the taint");
        }
    }

    /// A sibling that calls nothing dirty keeps its verdict — the taint follows
    /// edges, it does not flood.
    #[test]
    fn test_slot_preserving_the_taint_does_not_reach_an_unrelated_function() {
        let p = program_of(vec![
            func(0, vec![call_stmt(1)]),
            func(1, vec![assign(field_lv(self_expr(), 0))]),
            func(2, vec![assign(index_lv(arr(), int(0)))]),
        ]);
        assert!(!preserves(&p, 0));
        assert!(!preserves(&p, 1));
        assert!(preserves(&p, 2), "fn 2 calls nothing and writes an element");
    }

    /// Two callers of one disturbing callee both inherit it.
    #[test]
    fn test_slot_preserving_a_diamond_taints_both_callers() {
        let p = program_of(vec![
            func(0, vec![call_stmt(2)]),
            func(1, vec![call_stmt(2)]),
            func(2, vec![assign(field_lv(self_expr(), 0))]),
        ]);
        assert!(!preserves(&p, 0));
        assert!(!preserves(&p, 1));
    }

    /// Direct self-recursion terminates and keeps a clean verdict.
    #[test]
    fn test_slot_preserving_clean_self_recursion_preserves() {
        let p = program_of(vec![func(0, vec![call_stmt(0)])]);
        assert!(preserves(&p, 0));
    }

    /// And a self-recursive body that writes a field does not.
    #[test]
    fn test_slot_preserving_dirty_self_recursion_disturbs() {
        let p = program_of(vec![func(
            0,
            vec![call_stmt(0), assign(field_lv(self_expr(), 0))],
        )]);
        assert!(!preserves(&p, 0));
    }

    /// A three-node cycle with one dirty member taints the whole cycle.
    #[test]
    fn test_slot_preserving_a_three_node_cycle_propagates_all_the_way_round() {
        let p = program_of(vec![
            func(0, vec![call_stmt(1)]),
            func(1, vec![call_stmt(2)]),
            func(2, vec![call_stmt(0), assign(field_lv(self_expr(), 0))]),
        ]);
        for id in 0..3 {
            assert!(!preserves(&p, id), "fn {id} is on the cycle");
        }
    }

    /// An empty program answers without panicking, and answers nothing.
    #[test]
    fn test_slot_preserving_an_empty_program_is_empty() {
        assert!(compute(&program_of(vec![])).is_empty());
    }
}

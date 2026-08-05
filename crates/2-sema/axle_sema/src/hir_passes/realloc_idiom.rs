//! Recognising a hand-written `realloc` — an allocation that supersedes a buffer
//! whose contents are copied into it and which is then released.
//!
//! ```text
//! let old = self.data;            // bind the buffer about to be replaced
//! self.data = malloc<T>(newCap);  // a bigger one
//! arraycopy(self.data, old, ..n); // carry the live prefix across
//! free_array(old);                // release the old block
//! ```
//!
//! Those statements are one `realloc`. Stamping the pair on the allocation
//! ([`axle_hir::HirReallocSource`]) and deleting the copy and the free lets
//! codegen hand both to the allocator, which extends the block in place whenever
//! it can — deleting the copy outright rather than making it cheaper.
//!
//! **Not a growth optimisation.** The fact recognised here is *a buffer is
//! copied into another and then released*; growing a container is one instance,
//! and shrink-to-fit, a compaction, or any move between two owned buffers are
//! the same shape. Keying on the copy and the free rather than on a grow helper
//! is what makes that so.
//!
//! # Why this is the most dangerous rewrite in this file's neighbourhood
//!
//! It **deletes a free**. A wrong recognition leaks, or keeps using a buffer the
//! allocator has already moved. So every gate below defaults to leaving the
//! statements exactly as they are:
//!
//! - the old buffer is a **local bound once** to the very place the allocation
//!   overwrites, and is read *nowhere* outside the copy and the free — after the
//!   rewrite it names memory `realloc` may have moved;
//! - the copy's destination is that place and its source is that local, so it
//!   preserves a prefix and `realloc` keeping `min(old, new)` bytes subsumes it;
//! - the free releases the **block only** (`ArrayElementCleanup::None`); a free
//!   that also tears elements down is not a `realloc`, which moves those
//!   elements into the new block rather than destroying them;
//! - the allocation is in the tier the C allocator owns
//!   ([`HirAllocStrategy::LibcMalloc`]) and is not zero-filled — `realloc`
//!   cannot honour a zeroing contract on the tail it adds, and no other tier's
//!   deallocator pairs with it.
//!
//! Anything else is left alone, which costs an optimisation and never a buffer.
//!
//! # Why the stdlib build is excluded
//!
//! The rewrite is **destructive and one-shot**: the stamp and the deletion are
//! two halves of one fact, and the deletion consumes the very shape the
//! recognition keys on. A generic container's method body is lowered once at
//! stdlib-build time and travels to every user compile as a serialised
//! `generic_body`, where [`axle_hir::HirMallocArray::supersedes`] does not
//! follow it (the payload holds node ids of a body that is renumbered on
//! monomorphisation). Rewriting there would ship a body whose copy and free are
//! gone and whose stamp is not — an allocation nothing fills, and one no later
//! run can recognise again, because the copy and the free it would match are the
//! ones already deleted.
//!
//! So the pass runs on user compiles only. The carried body arrives intact and
//! is recognised there, on the monomorphised instance codegen actually emits.
//!
//! # Why an un-instantiated generic template is excluded
//!
//! A user compile holds `ArrayList<T>`'s method *twice*: the template still
//! spelled over `TypeParam(0)`, and one fully substituted clone per
//! `ArrayList<C>` the program mentions. Only the clone is emitted
//! ([`axle_hir::HirFunction::is_template_body`] — codegen skips the template),
//! and only the clone can answer this pass's questions.
//!
//! On the template every gate reads the *spelling* rather than the element type:
//! `ArrayElementCleanup::classify` has no arm for `TypeParam`, so the free looks
//! block-only and the allocation looks not-zero-filled — for **every** element
//! type at once, including the `Shared<U>` and owned-class ones whose concrete
//! instance this pass refuses. Recognising there answers the question for a type
//! that does not exist yet, and answers it with the one verdict that is never
//! refused.
//!
//! Hence the [`axle_hir::HirFunction::is_template_body`] skip below, and hence
//! this pass's schedule slot *after* `template_body` — read any earlier and the
//! flag is the template's own stale `true`, carried by every clone.

use axle_hir::visitor::{walk_hir_block_mut, walk_hir_expr, HirVisit, HirVisitMut};
use axle_hir::{
    ArrayElementCleanup, HirAllocStrategy, HirBlock, HirExpr, HirExprKind, HirLValue, HirProgram,
    HirReallocSource, HirStmt, HirStmtKind, HirType, LocalId,
};

/// Rewrite every recognised allocation / copy / free into one stamped
/// allocation.
pub(crate) fn run(program: &mut HirProgram) {
    // A body rewritten here is serialised without its stamp and can never be
    // recognised again — see the module docs. Leave the stdlib build's bodies
    // whole so the user compile can recognise them.
    if program.is_stdlib_build {
        return;
    }
    for f in program.iter_user_functions_mut() {
        // An un-instantiated generic template answers every gate off
        // `TypeParam` instead of the element type, and is never emitted — see
        // the module docs. Its substituted clones are stamped `false` by
        // `template_body` (which the schedule pins ahead of this pass) and are
        // where the idiom is recognised.
        if f.is_async || f.is_template_body {
            continue;
        }
        rewrite_block(&mut f.body);
    }
    program.analyses_run.realloc_idiom = true;
}

/// Recognise the idiom in `block` and in every block nested under it.
///
/// Descent is the visitor's, not this pass's: a statement kind added later that
/// carries a block is reached because `walk_hir_block_mut` reaches it, so the
/// recogniser cannot quietly stop seeing part of a body. The rewrite runs on the
/// enclosing block *before* the walk descends, which is the order that matters —
/// [`find`] reads a flat statement list, and a nested block is a separate one.
fn rewrite_block(block: &mut HirBlock) {
    Folder.visit_block(block);
}

/// The rewrite, as a visitor whose only hook is the block itself.
struct Folder;

impl HirVisitMut for Folder {
    fn visit_block(&mut self, block: &mut HirBlock) {
        if let Some(plan) = find(block) {
            apply(block, plan);
        }
        walk_hir_block_mut(self, block);
    }
}

/// A recognised rewrite: which statements to delete, and what to stamp.
struct Plan {
    /// The expression naming the superseded buffer — the freed pointer itself,
    /// reused rather than synthesised, so it keeps the node id and type the
    /// front-end gave it.
    old_expr: HirExpr,
    /// Index of the `place = malloc(...)` statement to stamp.
    alloc: usize,
    /// Index of the copy, deleted.
    copy: usize,
    /// Index of the `free_array(old)`, deleted.
    free: usize,
    /// The copy's element count — the witness kept on the stamp.
    preserved: HirExpr,
}

/// The plan for `block`, if its statement list holds exactly one recognisable
/// idiom.
fn find(block: &HirBlock) -> Option<Plan> {
    let stmts = &block.stmts;
    let free = stmts.iter().position(|s| freed_local(s).is_some())?;
    let old = freed_local(&stmts[free])?;
    let decl = stmts[..free]
        .iter()
        .position(|s| matches!(&s.kind, HirStmtKind::VariableDecl(d) if d.local == old))?;
    let init = match &stmts[decl].kind {
        HirStmtKind::VariableDecl(d) => d.init.as_ref()?,
        _ => return None,
    };
    if !matches!(init.ty, HirType::Array { .. }) {
        return None;
    }
    let place = place_key(init)?;
    let alloc = (decl + 1..free).find(|&i| allocates_into(&stmts[i], &place))?;
    let copy = (alloc + 1..free).find(|&i| copy_between(&stmts[i], &place, old).is_some())?;
    let preserved = copy_between(&stmts[copy], &place, old)?;
    // Nowhere else may name the old buffer: after the rewrite it is memory the
    // allocator may have moved, and the free that bounded its life is gone.
    // The block's tail counts as "elsewhere" — it is an expression of this
    // block like any statement, and scanning only `stmts` would let
    // `{ …; free(old); old[0] }` fold into a read of a moved buffer.
    let elsewhere = stmts
        .iter()
        .enumerate()
        .filter(|&(i, _)| i != decl && i != copy && i != free)
        .filter(|(_, s)| mentions_local(s, old))
        .count();
    if block
        .result
        .as_deref()
        .is_some_and(|tail| expr_mentions_local(tail, old))
    {
        return None;
    }
    let old_expr = freed_ptr(&stmts[free])?.clone();
    (elsewhere == 0).then_some(Plan {
        old_expr,
        alloc,
        copy,
        free,
        preserved,
    })
}

/// Stamp the allocation and drop the two statements it subsumes.
///
/// The deletion is **conditional on the stamp landing**. Both halves address the
/// same statement, so a mismatch is unreachable — but if it ever became
/// reachable, deleting the copy and the free without recording who refills the
/// buffer is precisely the silent miscompile this pass must never produce, and
/// it would look identical to a successful rewrite from the outside. Leaving the
/// statements alone costs the optimisation and nothing else.
fn apply(block: &mut HirBlock, plan: Plan) {
    let mut stamped = false;
    if let HirStmtKind::Expression(e) = &mut block.stmts[plan.alloc].kind {
        if let HirExprKind::Assign(a) = &mut e.kind {
            if let HirExprKind::MallocArray(m) = &mut a.value.kind {
                m.supersedes = Some(Box::new(HirReallocSource {
                    old: Box::new(plan.old_expr),
                    preserved: Box::new(plan.preserved),
                }));
                stamped = true;
            }
        }
    }
    if !stamped {
        return;
    }
    // Descending, so the earlier index stays valid.
    block.stmts.remove(plan.free);
    block.stmts.remove(plan.copy);
}

/// A place expressed as a comparable key — a self field or a local.
#[derive(PartialEq, Eq, Clone, Copy)]
enum PlaceKey {
    SelfField(u32),
    Local(u32),
}

fn place_key(e: &HirExpr) -> Option<PlaceKey> {
    match &e.kind {
        HirExprKind::Field(f) if is_self(&f.receiver) => Some(PlaceKey::SelfField(f.index)),
        HirExprKind::Local(id) => Some(PlaceKey::Local(id.0)),
        _ => None,
    }
}

fn lvalue_key(lv: &HirLValue) -> Option<PlaceKey> {
    match lv {
        HirLValue::Field {
            receiver, index, ..
        } if is_self(receiver) => Some(PlaceKey::SelfField(*index)),
        HirLValue::Local(id) => Some(PlaceKey::Local(id.0)),
        _ => None,
    }
}

fn is_self(e: &HirExpr) -> bool {
    matches!(&e.kind, HirExprKind::SelfExpr)
        || matches!(&e.kind, HirExprKind::Param(id) if id.0 == 0)
}

/// `place = malloc<T>(count)` in the one tier `realloc` can take over.
fn allocates_into(st: &HirStmt, place: &PlaceKey) -> bool {
    let HirStmtKind::Expression(e) = &st.kind else {
        return false;
    };
    let HirExprKind::Assign(a) = &e.kind else {
        return false;
    };
    if lvalue_key(&a.target) != Some(*place) {
        return false;
    }
    let HirExprKind::MallocArray(m) = &a.value.kind else {
        return false;
    };
    matches!(m.strategy, HirAllocStrategy::LibcMalloc) && !m.zero_data && m.supersedes.is_none()
}

/// The prefix `place[..n] = old[..n]` carried across, whichever way the front
/// end spells it — the count `n`.
///
/// Both spellings occur and only one of them is the obvious one. A bulk
/// [`HirStmtKind::ArrayCopy`] is what a `memcpy`-shaped copy lowers to; a
/// container's own grow helper keeps an explicit `while` loop, because the
/// bulk-copy recogniser does not claim a field-to-local copy. Matching only the
/// bulk form saw nothing at all on the container this exists for.
fn copy_between(st: &HirStmt, place: &PlaceKey, old: LocalId) -> Option<HirExpr> {
    match &st.kind {
        HirStmtKind::ArrayCopy(c) => {
            (place_key(&c.dst)? == *place && is_local(&c.src, old)).then(|| (*c.range.hi).clone())
        }
        HirStmtKind::While(_) => copy_loop(st, place, old),
        _ => None,
    }
}

/// The counter increment, whichever way the loop body spells it.
enum Bump<'a> {
    /// The body's tail expression — `{ …; i = i + 1 }`, which is how a bump
    /// without a trailing semicolon lowers.
    Tail(&'a HirExpr),
    /// A statement — `{ …; i = i + 1; }`.
    Stmt(&'a HirStmt),
}

/// `while (i < n) { place[i] = old[i]; i = i + 1 }` — the count `n`, when the
/// body does exactly that and nothing more.
fn copy_loop(st: &HirStmt, place: &PlaceKey, old: LocalId) -> Option<HirExpr> {
    let HirStmtKind::While(w) = &st.kind else {
        return None;
    };
    let HirExprKind::CmpBinary(c) = &w.condition.kind else {
        return None;
    };
    if !matches!(c.op, axle_hir::CmpOp::Less) {
        return None;
    }
    let HirExprKind::Local(counter) = &c.lhs.kind else {
        return None;
    };
    let (store, bump) = match (w.body.stmts.as_slice(), w.body.result.as_ref()) {
        ([s], Some(b)) => (s, Bump::Tail(b)),
        ([s, b], None) => (s, Bump::Stmt(b)),
        _ => return None,
    };
    // `place[counter] = old[counter]`.
    let HirStmtKind::Expression(se) = &store.kind else {
        return None;
    };
    let HirExprKind::Assign(sa) = &se.kind else {
        return None;
    };
    let HirLValue::Index { receiver, idx, .. } = &sa.target else {
        return None;
    };
    if place_key(receiver)? != *place || !is_local(idx, *counter) {
        return None;
    }
    let HirExprKind::Index(read) = &sa.value.kind else {
        return None;
    };
    if !is_local(&read.receiver, old) || !is_local(&read.idx, *counter) {
        return None;
    }
    // `counter = counter + 1`.
    let bump_expr = match bump {
        Bump::Tail(e) => e,
        Bump::Stmt(s) => match &s.kind {
            HirStmtKind::Expression(e) => e,
            _ => return None,
        },
    };
    let HirExprKind::Assign(ba) = &bump_expr.kind else {
        return None;
    };
    if lvalue_key(&ba.target)? != PlaceKey::Local(counter.0) {
        return None;
    }
    let HirExprKind::ArithBinary(add) = &ba.value.kind else {
        return None;
    };
    (matches!(add.op, axle_hir::ArithOp::Add)
        && is_local(&add.lhs, *counter)
        && matches!(add.rhs.kind, HirExprKind::IntLiteral(1)))
    .then(|| (*c.rhs).clone())
}

fn is_local(e: &HirExpr, id: LocalId) -> bool {
    matches!(&e.kind, HirExprKind::Local(l) if *l == id)
}

/// The freed pointer expression of a block-only `free_array`.
fn freed_ptr(st: &HirStmt) -> Option<&HirExpr> {
    match &st.kind {
        HirStmtKind::FreeArray {
            ptr,
            element_cleanup: ArrayElementCleanup::None,
        } => Some(ptr),
        _ => None,
    }
}

/// `free_array(local)` releasing the block and nothing inside it.
fn freed_local(st: &HirStmt) -> Option<LocalId> {
    match &freed_ptr(st)?.kind {
        HirExprKind::Local(id) => Some(*id),
        _ => None,
    }
}

/// A subtree walk that stops at the first read of one local.
struct Mentions(bool, LocalId);

impl HirVisit for Mentions {
    fn visit_expr(&mut self, e: &HirExpr) {
        if matches!(&e.kind, HirExprKind::Local(l) if *l == self.1) {
            self.0 = true;
        }
        if !self.0 {
            walk_hir_expr(self, e);
        }
    }
}

/// Does `st`'s subtree read the local at all?
fn mentions_local(st: &HirStmt, id: LocalId) -> bool {
    let mut w = Mentions(false, id);
    axle_hir::visitor::walk_hir_stmt(&mut w, st);
    w.0
}

/// Does `e`'s subtree read the local at all? The block-tail counterpart of
/// [`mentions_local`] — a tail is an expression, not a statement, so the
/// statement walk cannot reach it.
fn expr_mentions_local(e: &HirExpr, id: LocalId) -> bool {
    let mut w = Mentions(false, id);
    w.visit_expr(e);
    w.0
}

#[cfg(test)]
mod tests {
    use super::*;
    use axle_common::lang::Mutability;
    use axle_diagnostics::Span;
    use axle_hir::{
        ArithOp, ArrayBulkMode, ArraySize, BoundsCheckPolicy, CmpOp, HirArithBinary,
        HirArrayCopyStmt, HirAssignExpr, HirBlock, HirCmpBinary, HirFieldExpr, HirIndexExpr,
        HirLoopMeta, HirMallocArray, HirRangeBinary, HirVariableDecl, HirWhileStmt,
        IndexSignedness, MallocRuntimeCheck, TypeId,
    };

    fn sp() -> Span {
        Span::new(0, 1)
    }

    /// The buffer's element type — `i64[]`, the array type the decl's
    /// `init` must carry for the recogniser to consider it at all.
    fn arr_ty() -> HirType {
        HirType::Array {
            elem: Box::new(HirType::I64),
            size: ArraySize::Dynamic,
        }
    }

    fn expr(ty: HirType, kind: HirExprKind) -> HirExpr {
        HirExpr::new(axle_hir::HirNodeId::new(0), sp(), ty, kind)
    }

    fn local(id: u32) -> HirExpr {
        expr(arr_ty(), HirExprKind::Local(LocalId::new(id)))
    }

    fn int(v: i64) -> HirExpr {
        expr(HirType::I64, HirExprKind::IntLiteral(v))
    }

    /// `self.data` — the place the allocation overwrites.
    fn self_data() -> HirExpr {
        expr(
            arr_ty(),
            HirExprKind::Field(HirFieldExpr::new(
                Box::new(expr(HirType::Unit, HirExprKind::SelfExpr)),
                0,
                TypeId::new(1),
            )),
        )
    }

    fn self_data_lvalue() -> HirLValue {
        HirLValue::Field {
            receiver: Box::new(expr(HirType::Unit, HirExprKind::SelfExpr)),
            index: 0,
            origin: TypeId::new(1),
        }
    }

    /// `let old = self.data;`
    fn decl_old() -> HirStmt {
        HirStmt::new(
            HirStmtKind::VariableDecl(HirVariableDecl {
                local: LocalId::new(0),
                name: "old".into(),
                ty: arr_ty(),
                init: Some(self_data()),
                mutability: Mutability::Mutable,
            }),
            sp(),
        )
    }

    /// `self.data = malloc<i64>(n)` in the tier and shape the recogniser accepts.
    fn alloc_stmt(strategy: HirAllocStrategy, zero_data: bool) -> HirStmt {
        HirStmt::new(
            HirStmtKind::Expression(expr(
                arr_ty(),
                HirExprKind::Assign(HirAssignExpr {
                    target: self_data_lvalue(),
                    value: Box::new(expr(
                        arr_ty(),
                        HirExprKind::MallocArray(HirMallocArray {
                            elem: HirType::I64,
                            count: Box::new(int(16)),
                            strategy,
                            runtime_check: MallocRuntimeCheck::None,
                            zero_data,
                            supersedes: None,
                        }),
                    )),
                }),
            )),
            sp(),
        )
    }

    /// The bulk spelling — `arraycopy(self.data, old, ..n)`.
    fn bulk_copy() -> HirStmt {
        HirStmt::new(
            HirStmtKind::ArrayCopy(HirArrayCopyStmt {
                dst: self_data(),
                src: local(0),
                elem_ty: HirType::I64,
                range: HirRangeBinary {
                    inclusive: false,
                    lo: Box::new(int(0)),
                    hi: Box::new(int(8)),
                    signedness: Default::default(),
                },
                lower_mode: ArrayBulkMode::RuntimeIntrinsic,
            }),
            sp(),
        )
    }

    /// `self.data[i] = old[i]` — the loop body's single store.
    fn copy_store() -> HirStmt {
        HirStmt::new(
            HirStmtKind::Expression(expr(
                HirType::I64,
                HirExprKind::Assign(HirAssignExpr {
                    target: HirLValue::Index {
                        receiver: Box::new(self_data()),
                        idx: Box::new(counter()),
                        idx_signedness: IndexSignedness::default(),
                        check: BoundsCheckPolicy::default(),
                        len_source: axle_hir::HirLenSource::Unknown,
                    },
                    value: Box::new(expr(
                        HirType::I64,
                        HirExprKind::Index(HirIndexExpr {
                            receiver: Box::new(local(0)),
                            idx: Box::new(counter()),
                            idx_signedness: IndexSignedness::default(),
                            check: BoundsCheckPolicy::default(),
                            len_source: axle_hir::HirLenSource::Unknown,
                        }),
                    )),
                }),
            )),
            sp(),
        )
    }

    fn counter() -> HirExpr {
        expr(HirType::I64, HirExprKind::Local(LocalId::new(1)))
    }

    /// `i = i + 1`.
    fn bump() -> HirExpr {
        expr(
            HirType::I64,
            HirExprKind::Assign(HirAssignExpr {
                target: HirLValue::Local(LocalId::new(1)),
                value: Box::new(expr(
                    HirType::I64,
                    HirExprKind::ArithBinary(HirArithBinary {
                        op: ArithOp::Add,
                        lhs: Box::new(counter()),
                        rhs: Box::new(expr(HirType::I64, HirExprKind::IntLiteral(1))),
                        unified_ty: HirType::I64,
                        signedness: Default::default(),
                    }),
                )),
            }),
        )
    }

    /// `while (i < n) { self.data[i] = old[i]; <bump> }` — `tail_bump`
    /// selects whether the increment is the block's trailing expression
    /// (how a bump without a semicolon lowers) or a statement.
    fn copy_while(tail_bump: bool) -> HirStmt {
        let body = if tail_bump {
            HirBlock::with_result(vec![copy_store()], bump(), sp())
        } else {
            HirBlock::new(
                vec![
                    copy_store(),
                    HirStmt::new(HirStmtKind::Expression(bump()), sp()),
                ],
                sp(),
            )
        };
        HirStmt::new(
            HirStmtKind::While(HirWhileStmt {
                condition: expr(
                    HirType::Bool,
                    HirExprKind::CmpBinary(HirCmpBinary {
                        op: CmpOp::Less,
                        lhs: Box::new(counter()),
                        rhs: Box::new(int(8)),
                        unified_ty: HirType::I64,
                        signedness: Default::default(),
                    }),
                ),
                body,
                bounds_prechecks: Vec::new(),
                meta: HirLoopMeta::default(),
            }),
            sp(),
        )
    }

    /// `free_array(old)` releasing the block only.
    fn free_old(cleanup: ArrayElementCleanup) -> HirStmt {
        HirStmt::new(
            HirStmtKind::FreeArray {
                ptr: local(0),
                element_cleanup: cleanup,
            },
            sp(),
        )
    }

    /// The accepted four-statement shape, with the copy spelled `copy`.
    fn idiom(copy: HirStmt) -> HirBlock {
        HirBlock::new(
            vec![
                decl_old(),
                alloc_stmt(HirAllocStrategy::LibcMalloc, false),
                copy,
                free_old(ArrayElementCleanup::None),
            ],
            sp(),
        )
    }

    /// The stamp on the block's allocation statement, if any.
    fn stamp_of(block: &HirBlock) -> Option<&axle_hir::HirReallocSource> {
        for st in &block.stmts {
            if let HirStmtKind::Expression(e) = &st.kind {
                if let HirExprKind::Assign(a) = &e.kind {
                    if let HirExprKind::MallocArray(m) = &a.value.kind {
                        return m.supersedes.as_deref();
                    }
                }
            }
        }
        None
    }

    /// A refusal must leave the block *exactly* as it was: no stamp, and
    /// both the copy and the free still standing. Half a rewrite — the
    /// deletion without the stamp — is the silent miscompile this pass
    /// exists to avoid, and it is invisible from the stamp alone.
    fn assert_untouched(block: &HirBlock, why: &str) {
        assert!(stamp_of(block).is_none(), "{why}: must not stamp");
        assert_eq!(block.stmts.len(), 4, "{why}: must delete nothing");
        assert!(
            block
                .stmts
                .iter()
                .any(|s| matches!(&s.kind, HirStmtKind::FreeArray { .. })),
            "{why}: the free must survive"
        );
    }

    #[test]
    fn test_realloc_idiom_bulk_array_copy_is_stamped_and_folded() {
        let mut block = idiom(bulk_copy());
        rewrite_block(&mut block);
        assert!(
            stamp_of(&block).is_some(),
            "the bulk copy shape is accepted"
        );
        assert_eq!(block.stmts.len(), 2, "the copy and the free are subsumed");
    }

    #[test]
    fn test_realloc_idiom_copy_loop_with_tail_bump_is_stamped_and_folded() {
        let mut block = idiom(copy_while(true));
        rewrite_block(&mut block);
        assert!(
            stamp_of(&block).is_some(),
            "a bump in block-tail position is accepted"
        );
        assert_eq!(block.stmts.len(), 2);
    }

    #[test]
    fn test_realloc_idiom_copy_loop_with_statement_bump_is_stamped_and_folded() {
        let mut block = idiom(copy_while(false));
        rewrite_block(&mut block);
        assert!(
            stamp_of(&block).is_some(),
            "a bump in statement position is accepted"
        );
        assert_eq!(block.stmts.len(), 2);
    }

    #[test]
    fn test_realloc_idiom_element_cleanup_free_is_refused() {
        // A free that tears elements down is not a `realloc`: `realloc`
        // moves those elements into the new block rather than destroying
        // them, so folding it would run every element's destructor and
        // then keep using the results.
        let mut block = HirBlock::new(
            vec![
                decl_old(),
                alloc_stmt(HirAllocStrategy::LibcMalloc, false),
                bulk_copy(),
                free_old(ArrayElementCleanup::RefcountDec(
                    None,
                    axle_hir::RefcountAtomicity::Atomic,
                )),
            ],
            sp(),
        );
        rewrite_block(&mut block);
        assert_untouched(&block, "a per-element cleanup free");
    }

    #[test]
    fn test_realloc_idiom_non_libc_tier_is_refused() {
        // No other tier's deallocator pairs with `realloc`.
        let mut block = HirBlock::new(
            vec![
                decl_old(),
                alloc_stmt(HirAllocStrategy::HugeAlloc, false),
                bulk_copy(),
                free_old(ArrayElementCleanup::None),
            ],
            sp(),
        );
        rewrite_block(&mut block);
        assert_untouched(&block, "the huge-alloc tier");
    }

    #[test]
    fn test_realloc_idiom_zero_filled_allocation_is_refused() {
        // `realloc` cannot honour a zeroing contract on the tail it adds.
        let mut block = HirBlock::new(
            vec![
                decl_old(),
                alloc_stmt(HirAllocStrategy::LibcMalloc, true),
                bulk_copy(),
                free_old(ArrayElementCleanup::None),
            ],
            sp(),
        );
        rewrite_block(&mut block);
        assert_untouched(&block, "a zero-filled allocation");
    }

    #[test]
    fn test_realloc_idiom_old_buffer_read_elsewhere_is_refused() {
        // After the rewrite the old buffer names memory the allocator may
        // have moved, and the free that bounded its life is gone.
        let mut block = idiom(bulk_copy());
        block.stmts.push(HirStmt::new(
            HirStmtKind::Expression(expr(
                HirType::I64,
                HirExprKind::Index(HirIndexExpr {
                    receiver: Box::new(local(0)),
                    idx: Box::new(int(0)),
                    idx_signedness: IndexSignedness::default(),
                    check: BoundsCheckPolicy::default(),
                    len_source: axle_hir::HirLenSource::Unknown,
                }),
            )),
            sp(),
        ));
        rewrite_block(&mut block);
        assert!(
            stamp_of(&block).is_none(),
            "a later read of the old buffer must refuse the fold"
        );
        assert_eq!(block.stmts.len(), 5, "nothing is deleted");
    }

    #[test]
    fn test_realloc_idiom_old_buffer_read_by_the_block_tail_is_refused() {
        // The tail is an expression of this block like any statement: after
        // the rewrite it would read a buffer the allocator may have moved,
        // with the free that bounded its life gone.
        let mut block = idiom(bulk_copy());
        block.result = Some(Box::new(expr(
            HirType::I64,
            HirExprKind::Index(HirIndexExpr {
                receiver: Box::new(local(0)),
                idx: Box::new(int(0)),
                idx_signedness: IndexSignedness::default(),
                check: BoundsCheckPolicy::default(),
                len_source: axle_hir::HirLenSource::Unknown,
            }),
        )));
        rewrite_block(&mut block);
        assert_untouched(&block, "a tail read of the old buffer");
    }

    #[test]
    fn test_realloc_idiom_generic_template_body_is_left_whole() {
        // A template answers every gate off `TypeParam` — the free reads
        // block-only and the allocation not-zero-filled for *every* element
        // type at once, including the `Shared<U>` and owned-class ones whose
        // substituted clone this pass refuses. And it is never emitted, so
        // folding it can only consume the shape its clones are recognised by.
        let mut program = HirProgram::new();
        program.push_function(axle_hir::HirFunction {
            name: "ArrayList.__growTo".into(),
            body: idiom(bulk_copy()),
            is_template_body: true,
            span: sp(),
            ..Default::default()
        });
        run(&mut program);
        assert_untouched(&program.functions[0].body, "a generic template body");
    }

    #[test]
    fn test_realloc_idiom_without_a_free_is_refused() {
        // The free is what makes the pair a `realloc` rather than two
        // independent buffers, one of which happens to be copied.
        let mut block = HirBlock::new(
            vec![
                decl_old(),
                alloc_stmt(HirAllocStrategy::LibcMalloc, false),
                bulk_copy(),
            ],
            sp(),
        );
        rewrite_block(&mut block);
        assert!(stamp_of(&block).is_none(), "no free: no realloc");
        assert_eq!(block.stmts.len(), 3, "nothing is deleted");
    }

    #[test]
    fn test_realloc_idiom_without_a_copy_is_refused() {
        // Nothing carried the old contents across, so the allocation does
        // not supersede the buffer — it replaces it.
        let mut block = HirBlock::new(
            vec![
                decl_old(),
                alloc_stmt(HirAllocStrategy::LibcMalloc, false),
                free_old(ArrayElementCleanup::None),
            ],
            sp(),
        );
        rewrite_block(&mut block);
        assert!(stamp_of(&block).is_none(), "no copy: no realloc");
        assert_eq!(block.stmts.len(), 3, "nothing is deleted");
    }

    #[test]
    fn test_realloc_idiom_stdlib_build_is_left_whole() {
        // The rewrite is destructive and its stamp does not survive
        // serialisation, so a body rewritten at stdlib-build time would
        // reach every user compile with the copy and the free gone and
        // nothing recording who refills the buffer.
        let mut program = HirProgram::new();
        program.is_stdlib_build = true;
        program.push_function(axle_hir::HirFunction {
            name: "ArrayList.__growTo".into(),
            body: idiom(bulk_copy()),
            span: sp(),
            ..Default::default()
        });
        run(&mut program);
        assert_untouched(&program.functions[0].body, "the stdlib build");
    }

    #[test]
    fn test_realloc_idiom_user_build_stamps_the_carried_body() {
        // The mirror of the case above: the same body in a user compile is
        // exactly where the idiom must be recognised.
        let mut program = HirProgram::new();
        program.push_function(axle_hir::HirFunction {
            name: "ArrayList<i64>.__growTo".into(),
            body: idiom(bulk_copy()),
            span: sp(),
            ..Default::default()
        });
        run(&mut program);
        assert!(
            stamp_of(&program.functions[0].body).is_some(),
            "a user compile recognises the carried body"
        );
    }
}

//! Desugar an array literal targeting a **dynamic** `T[]` slot into
//! `new T[N]` + per-slot stores, so the buffer has a *name* from the
//! moment it exists rather than a value that only materialises once every
//! element has been evaluated.
//!
//! Entry: [`desugar_into_dynamic_slot`], called by
//! [`super::collections::finish_array`] once it has the lowered element
//! expressions, the element type, and the fact that the literal flows
//! into a dynamic slot. Exit: a value-block `{ let __t = new T[N];
//! __t[0] = e0; …; __t }` typed `T[]`, which the enclosing `let` / field
//! store accepts into its `T[]` slot by identity.
//!
//! **Two shapes want the name**, and either alone justifies the desugar:
//!
//! *An owning element.* The slot's teardown (`drop_insertion` → `FreeArray`)
//! reads a `[capacity|length]` header at `ptr - 8` and frees at `ptr - 16`,
//! then walks each slot for its per-element release (`RefcountDec` for
//! `Shared<U>`, the destructor for an owned class, the owned-string free). A
//! headerless inline `[N x elem]` buffer carries no such header, so that walk
//! runs over garbage — a double-free / OOB crash. The `new T[N]` buffer
//! carries the header the free assumes, and the per-slot stores route through
//! the move/copy-aware ownership machinery (`refcount_balance` co-owns a
//! copied `Shared<U>`; a fresh `share new` / `new` rvalue is a move; the
//! ownership check rejects a non-shared owned copy), so each referent is owned
//! exactly once.
//!
//! *A raising element.* An element that may leave the frame before it yields
//! its value (`axle_hir_facts::cfg::unwind::subtree_unwinds`) takes an exit that
//! bypasses the enclosing statement list, where the inline `HeapArrayInit` shape
//! is still an anonymous allocation nothing has bound yet — so no cleanup can
//! name it and the buffer leaks. Bound first, the buffer is an ordinary owned
//! local of the block, so the replay list the raising site carries reaches it
//! and the release is the same slot teardown, reading the same header. One shape
//! therefore serves both reasons.

use axle_common::Mutability;
use axle_diagnostics::Span;
use axle_hir::{
    AccessBytes, ArrayCountCheck, ArraySize, BoundsCheckPolicy, DataInit, HirAllocStrategy,
    HirAssignExpr, HirBlock, HirExpr, HirExprKind, HirLValue, HirLenSource, HirNewArray, HirStmt,
    HirStmtKind, HirType, HirVariableDecl, IndexSignedness, PassId, Reason, Stamped,
};

use crate::hir_builder::ctx::LowerCtx;

/// Debug name for the synthesised buffer temp the block binds and yields.
/// Cosmetic — the `LocalId` is the table key — so one shared name is fine.
const ARRAY_BUF_TMP_NAME: &str = "__array_buf";

/// Lower a non-empty literal `[e0, …, e{N-1}]` targeting a dynamic `T[]` slot
/// to `{ let __t = new T[N]; __t[i] = e_i; __t }`.
///
/// The buffer temp is typed `HeapOwned<T>` to match the `new T[N]`
/// init exactly; the block yields it as its tail, so `drop_insertion`
/// hoists it out of the block (moved into the enclosing slot) rather than
/// freeing it — the slot's owner frees the single headered buffer once.
/// The per-slot stores are ordinary `Assign(Index)` nodes the later
/// ownership / refcount passes balance per element.
pub(super) fn desugar_into_dynamic_slot(
    ctx: &mut LowerCtx,
    hir_elems: Vec<HirExpr>,
    elem_ty: HirType,
    span: Span,
) -> HirExpr {
    let n = hir_elems.len();
    // The buffer temp (and the block) are typed as the dynamic array slot:
    // this is what flows into a `T[]` field / return / `let` in every
    // assignability context (init AND return), and it is the truthful type for
    // indexing — the `new T[N]` buffer carries the same
    // `[capacity|length]` header a `Checked` `Array{Dynamic}` index reads.
    let buf_ty = HirType::Array {
        elem: Box::new(elem_ty.clone()),
        size: ArraySize::Dynamic,
    };

    let buf_id = ctx.alloc_local_id();
    ctx.push_local(buf_id, ARRAY_BUF_TMP_NAME, buf_ty.clone(), span);

    let mut stmts: Vec<HirStmt> = Vec::with_capacity(n + 1);
    stmts.push(new_array_decl(ctx, buf_id, &elem_ty, &buf_ty, n, span));
    let buf = BufferSlots {
        local: buf_id,
        ty: &buf_ty,
        count: n as u64,
    };
    for (i, elem) in hir_elems.into_iter().enumerate() {
        stmts.push(slot_store(ctx, &buf, i, elem, span));
    }

    let tail = ctx.make_expr(span, buf_ty.clone(), HirExprKind::Local(buf_id));
    ctx.make_expr(
        span,
        buf_ty,
        HirExprKind::Block(Box::new(HirBlock::with_result(stmts, tail, span))),
    )
}

/// `let __t : T[] = new T[N];` — the headered heap buffer bound to the
/// dynamic-array local. Node and binding carry the same `T[]`: that is what
/// `new T[n]` produces, and it is the truthful type for a buffer whose
/// `[capacity|length]` header the slot's index and free both read.
/// `data_init` stays zeroed (its default), and `runtime_check` is left at its
/// default for `alloc_routing` to finalise (it drops the non-negative guard on
/// the literal count).
fn new_array_decl(
    ctx: &mut LowerCtx,
    buf_id: axle_hir::LocalId,
    elem_ty: &HirType,
    buf_ty: &HirType,
    count: usize,
    span: Span,
) -> HirStmt {
    let count_expr = ctx.make_expr(span, HirType::I64, HirExprKind::IntLiteral(count as i128));
    let malloc = ctx.make_expr(
        span,
        buf_ty.clone(),
        HirExprKind::NewArray(HirNewArray {
            elem: elem_ty.clone(),
            count: Box::new(count_expr),
            strategy: HirAllocStrategy::default(),
            runtime_check: ArrayCountCheck::default(),
            count_ceiling: Default::default(),
            data_init: DataInit::default(),
            supersedes: None,
            confinement: Default::default(),
        }),
    );
    HirStmt::new(
        HirStmtKind::VariableDecl(HirVariableDecl {
            local: buf_id,
            name: ARRAY_BUF_TMP_NAME.to_string(),
            ty: buf_ty.clone(),
            init: Some(malloc),
            mutability: Mutability::Mutable,
        }),
        span,
    )
}

/// The synthesised buffer every slot store addresses: the binding it was bound
/// to, its dynamic-array type, and the element count `new T[N]` was given.
/// The three are one description of one buffer and travel together to every
/// slot, so they are grouped rather than threaded positionally (CONV-014).
struct BufferSlots<'a> {
    local: axle_hir::LocalId,
    ty: &'a HirType,
    count: u64,
}

/// `__t[i] = e_i;` — a per-slot store.
///
/// The bounds facts are decided here rather than left to their defaults,
/// because this is the only point that knows them: the buffer is
/// `new T[N]` and `i` is a literal in `[0, N)`, so the access is in bounds
/// by construction — [`BoundsCheckPolicy::Elided`] — and its length is the
/// compile-time `N` — [`axle_hir::HirLenSource::Const`]. `check_index_access`
/// runs at lowering over *source* index expressions and never sees this
/// synthesised one, so a defaulted `Checked` here would be a guard codegen
/// cannot emit (the count is on neither the receiver's type nor, for this
/// hand-built decl, the local's `static_buf_count`) — the pairing
/// [`axle_hir::HirLenSource`] exists to rule out. `idx_signedness` does ride
/// its default: `index_signedness` is an analysis pass and stamps this literal
/// index like any other.
fn slot_store(
    ctx: &mut LowerCtx,
    buf: &BufferSlots<'_>,
    i: usize,
    elem: HirExpr,
    span: Span,
) -> HirStmt {
    let idx = ctx.make_expr(span, HirType::I64, HirExprKind::IntLiteral(i as i128));
    let receiver = ctx.make_expr(span, buf.ty.clone(), HirExprKind::Local(buf.local));
    let store = ctx.make_expr(
        span,
        HirType::Unit,
        HirExprKind::Assign(HirAssignExpr {
            target: HirLValue::Index {
                receiver: Box::new(receiver),
                idx: Box::new(idx),
                idx_signedness: IndexSignedness::default(),
                check: Stamped::new(
                    BoundsCheckPolicy::Elided,
                    PassId::Lowering,
                    Reason::SynthesisedInBounds,
                ),
                len_source: HirLenSource::Const(buf.count),
                bytes: AccessBytes::default(),
            },
            value: Box::new(elem),
        }),
    );
    HirStmt::new(HirStmtKind::Expression(store), span)
}

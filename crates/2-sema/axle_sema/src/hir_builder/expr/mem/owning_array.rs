//! Desugar an owning-element array literal targeting a **dynamic** `T[]`
//! slot into `malloc<T>(N)` + per-slot stores.
//!
//! Entry: [`desugar_into_dynamic_slot`], called by
//! [`super::collections::finish_array`] once it has the lowered element
//! expressions, the element type, and the fact that the literal flows
//! into a dynamic slot. Exit: a value-block `{ let __t = malloc<T>(N);
//! __t[0] = e0; …; __t }` typed `HeapOwned<T>`, which the enclosing
//! `let` / field store accepts into its `T[]` slot (init-context
//! `HeapOwned<T>` → `Array{T, Dynamic}`).
//!
//! Why not the inline `ArrayInit`: a dynamic `T[]` slot's teardown
//! (`drop_insertion` → `FreeArray`) reads a `[capacity|length]` header at
//! `ptr - 8` and frees at `ptr - 16`, then walks each slot for its
//! per-element release (`RefcountDec` for `Shared<U>`, the destructor for
//! an owned class, the owned-string free). A headerless inline
//! `[N x elem]` buffer carries no such header, so that walk runs over
//! garbage — a double-free / OOB crash. The `malloc<T>(N)` buffer carries
//! the header the free assumes, and the per-slot stores route through the
//! move/copy-aware ownership machinery (`refcount_balance` co-owns a
//! copied `Shared<U>`; a fresh `new shared` / `new` rvalue is a move; the
//! ownership check rejects a non-shared owned copy), so each referent is
//! owned exactly once.

use crate::hir_builder::ctx::LowerCtx;
use axle_common::Mutability;
use axle_diagnostics::Span;
use axle_hir::{
    ArraySize, BoundsCheckPolicy, HirAllocStrategy, HirAssignExpr, HirBlock, HirExpr, HirExprKind,
    HirLValue, HirMallocArray, HirStmt, HirStmtKind, HirType, HirVariableDecl, IndexSignedness,
    MallocRuntimeCheck,
};

/// Debug name for the synthesised buffer temp the block binds and yields.
/// Cosmetic — the `LocalId` is the table key — so one shared name is fine.
const ARRAY_BUF_TMP_NAME: &str = "__owning_array_buf";

/// Lower a non-empty owning-element literal `[e0, …, e{N-1}]` targeting a
/// dynamic `T[]` slot to `{ let __t = malloc<T>(N); __t[i] = e_i; __t }`.
///
/// The buffer temp is typed `HeapOwned<T>` to match the `malloc<T>(N)`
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
    // The buffer temp (and the block) are typed as the dynamic array slot,
    // not `HeapOwned<T>`: this is what flows into a `T[]` field / return /
    // `let` in every assignability context (init AND return), and it is the
    // truthful type for indexing — the `malloc<T>(N)` buffer carries the same
    // `[capacity|length]` header a `Checked` `Array{Dynamic}` index reads.
    let buf_ty = HirType::Array {
        elem: Box::new(elem_ty.clone()),
        size: ArraySize::Dynamic,
    };

    let buf_id = ctx.alloc_local_id();
    ctx.push_local(buf_id, ARRAY_BUF_TMP_NAME, buf_ty.clone(), span);

    let mut stmts: Vec<HirStmt> = Vec::with_capacity(n + 1);
    stmts.push(malloc_decl(ctx, buf_id, &elem_ty, &buf_ty, n, span));
    for (i, elem) in hir_elems.into_iter().enumerate() {
        stmts.push(slot_store(ctx, buf_id, &buf_ty, i, elem, span));
    }

    let tail = ctx.make_expr(span, buf_ty.clone(), HirExprKind::Local(buf_id));
    ctx.make_expr(
        span,
        buf_ty,
        HirExprKind::Block(Box::new(HirBlock::with_result(stmts, tail, span))),
    )
}

/// `let __t : T[] = malloc<T>(N);` — the headered heap buffer bound to the
/// dynamic-array local. The `MallocArray` node keeps its own `HeapOwned<T>`
/// type (what `malloc<T>` produces); the decl re-types it to `T[]` so the
/// buffer flows into the dynamic slot. `zero_data` and `runtime_check` are
/// left at their defaults for `alloc_routing` to finalise (it zeroes an
/// owning-element buffer and drops the non-negative guard on the literal
/// count).
fn malloc_decl(
    ctx: &mut LowerCtx,
    buf_id: axle_hir::LocalId,
    elem_ty: &HirType,
    buf_ty: &HirType,
    count: usize,
    span: Span,
) -> HirStmt {
    let count_expr = ctx.make_expr(span, HirType::I64, HirExprKind::IntLiteral(count as i64));
    let malloc = ctx.make_expr(
        span,
        HirType::HeapOwned(Box::new(elem_ty.clone())),
        HirExprKind::MallocArray(HirMallocArray {
            elem: elem_ty.clone(),
            count: Box::new(count_expr),
            strategy: HirAllocStrategy::default(),
            runtime_check: MallocRuntimeCheck::default(),
            zero_data: false,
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

/// `__t[i] = e_i;` — a per-slot store. `idx_signedness` / `check` ride
/// their defaults; the `index_signedness` and `bounds` analyses stamp
/// them on this synthesised `Index` exactly as for a source-level write.
fn slot_store(
    ctx: &mut LowerCtx,
    buf_id: axle_hir::LocalId,
    buf_ty: &HirType,
    i: usize,
    elem: HirExpr,
    span: Span,
) -> HirStmt {
    let idx = ctx.make_expr(span, HirType::I64, HirExprKind::IntLiteral(i as i64));
    let receiver = ctx.make_expr(span, buf_ty.clone(), HirExprKind::Local(buf_id));
    let store = ctx.make_expr(
        span,
        HirType::Unit,
        HirExprKind::Assign(HirAssignExpr {
            target: HirLValue::Index {
                receiver: Box::new(receiver),
                idx: Box::new(idx),
                idx_signedness: IndexSignedness::default(),
                check: BoundsCheckPolicy::default(),
            },
            value: Box::new(elem),
        }),
    );
    HirStmt::new(HirStmtKind::Expression(store), span)
}

//! The array `for-of` desugar — `for (v of arr)` as the counted loop an
//! author would otherwise write by hand.
//!
//! # Pipeline role
//!
//! Entry: an already-lowered iterable whose type says it is an array
//! ([`is_countable`]), and an identifier pattern. Exit: an ordinary `Block`
//! holding a `Range` `for-of` — no new
//! `HirStmtKind`, so codegen keeps its single loop lowering
//! (`hir_codegen/loops/range/`) and there is no second emission path to keep
//! in step with the first.
//!
//! ```text
//! for (v of arr) { … }
//! ⇒  {
//!        for (__for_index of 0..arr.length) {
//!            let v = arr[__for_index];
//!            …
//!        }
//!    }
//! ```
//!
//! Two properties are worth stating, because they are what make the desugar
//! preferable to a dedicated loop shape rather than merely equivalent to one.
//! The counted form is exactly the one `hir_analyses::loop_bounds_hoist`
//! recognises — induction over `0..len(arr)` indexing `arr` — so the element
//! read carries no per-iteration bounds guard: the shorter source keeps the
//! elision the hand-written index loop only gets when its guard happens to be
//! spelled the recognised way. And the desugar emits nothing a user could not
//! have written, so `refcount_balance` and `drop_insertion` see the shape they
//! already handle for `let v = arr[i];` and need no case for an element that
//! owns something.

use crate::hir_builder::ctx::LowerCtx;
use axle_ast::statement::Block as AstBlock;
use axle_common::VectorizeHint;
use axle_diagnostics::Span;
use axle_hir::{
    HirBlock, HirExpr, HirExprKind, HirForPattern, HirStmt, HirStmtKind, HirType, LocalId,
};

/// The slot holding a computed iterable, evaluated once before the loop.
const ITER_NAME: &str = "__for_iter";
/// The induction variable of the desugared loop.
const INDEX_NAME: &str = "__for_index";

/// `true` when `ty` is something this desugar can count over: a type that
/// *says* it is a run of elements — `T[N]` or `T[]`, including behind a
/// pointer wrapper.
///
/// The restriction to what the type says is the point, and it is narrower
/// than "indexable". A local declared `T[]` and initialised from
/// `malloc<T>(n)` types as a plain `T*`, which is the same type `new T()`
/// has: at that point nothing separates a buffer of `T` from a single heap
/// `T`, and admitting it would turn `for (x of obj)` into a walk off the end
/// of one object. So the ambiguous shape keeps its E0517 rather than being
/// guessed at, and the loop accepts exactly the receivers whose length the
/// type itself accounts for — array literals, static arrays, array
/// parameters, and array-returning calls.
///
/// A `Range` is excluded because it *is* the counted loop already; it takes
/// the iterator path unchanged.
pub(super) fn is_countable(ty: &HirType) -> bool {
    !matches!(ty, HirType::Range(_)) && ty.peel_array().is_some()
}

/// Lower `for (<name> of <array>) <body>` into the block above.
pub(super) fn desugar(
    ctx: &mut LowerCtx,
    name: &str,
    array: HirExpr,
    body: &AstBlock,
    vectorize_hint: Option<VectorizeHint>,
    span: Span,
) -> HirStmt {
    let stmts = ctx.with_scope(|ctx| {
        let iter = IterSource::of(ctx, array, span);
        let elem_ty = super::element_type_of(&iter.ty);

        // The exclusive range is what makes the index proof sound — an
        // inclusive one would admit `length`, one past the end.
        let range = index_range(ctx, &iter, span);

        let index_local = declare_synthetic(ctx, INDEX_NAME, &HirType::I64, span);
        let pattern = HirForPattern::Identifier(index_local);
        // Pins `0 <= __for_index` and records `__for_index < length(arr)`
        // *before* the element read is built, which is what lets
        // `bounds::check_index_access` stamp that read `Elided`.
        super::bind_induction_range(ctx, &pattern, &range);

        let elem_local = super::declare_iter_binding(ctx, name, &elem_ty);
        ctx.push_local(elem_local, name, elem_ty.clone(), span);
        let element = index_element(ctx, &iter, index_local, span);
        let elem_decl = let_stmt(elem_local, name, &elem_ty, Some(element), span);

        let mut body_hir = super::lower_body_same_scope(ctx, body);
        body_hir.stmts.insert(0, elem_decl);

        let loop_stmt = HirStmt::new(
            HirStmtKind::ForOf(axle_hir::HirForOfStmt {
                pattern,
                iterable: range,
                body: body_hir,
                // Empty until `hir_analyses::loop_bounds_hoist` proves the
                // bound against the array the induction variable indexes.
                bounds_prechecks: Vec::new(),
                // Default false; populated by `analysis::loop_shape::run`
                // once the body is final.
                has_outer_continue: false,
                meta: axle_hir::HirLoopMeta::from_source_hint(vectorize_hint),
            }),
            span,
        );
        iter.decl.into_iter().chain([loop_stmt]).collect()
    });
    HirStmt::new(HirStmtKind::Block(HirBlock::new(stmts, span)), span)
}

/// The iterable in the form the loop needs it: readable twice — once for the
/// bound, once per element.
///
/// Whether that costs a binding is not a detail. Re-binding an array that is
/// *already* a binding would move it out of the author's local, so
/// `drop_insertion` would free the buffer at the end of the loop while the
/// author still holds it; and it would discard the declaring count
/// `hir_analyses::len_source` folds into the length stamp, dropping a
/// `malloc<T>(16)` local from a constant bound to a header load. So a pure
/// leaf is re-read as written, and only a computed iterable is evaluated once
/// into a binding — exactly what an author would have to write.
struct IterSource {
    /// Emitted before the loop when the iterable had to be evaluated; `None`
    /// when it was already a binding.
    decl: Option<HirStmt>,
    /// Re-materialised at each use rather than cloned, so the two reads carry
    /// distinct `HirNodeId`s — id 0 is mintable, and a shared id collides in
    /// any pass that memoises on one.
    leaf: HirExprKind,
    ty: HirType,
}

impl IterSource {
    fn of(ctx: &mut LowerCtx, array: HirExpr, span: Span) -> Self {
        let ty = array.ty.clone();
        if array.is_pure_leaf() {
            return Self {
                decl: None,
                leaf: array.kind,
                ty,
            };
        }
        let local = declare_synthetic(ctx, ITER_NAME, &ty, span);
        Self {
            decl: Some(let_stmt(local, ITER_NAME, &ty, Some(array), span)),
            leaf: HirExprKind::Local(local),
            ty,
        }
    }

    /// One fresh read of the iterable.
    fn read(&self, ctx: &mut LowerCtx, span: Span) -> HirExpr {
        ctx.make_expr(span, self.ty.clone(), self.leaf.clone())
    }
}

/// `0..<array>.length`, through the same producer `arr.length` goes through,
/// so the bound the loop counts to is the bound the guard is proven against.
fn index_range(ctx: &mut LowerCtx, iter: &IterSource, span: Span) -> HirExpr {
    let receiver = iter.read(ctx, span);
    let len = crate::hir_builder::expr::access_grp::access::array_len_of(ctx, receiver, span);
    let lo = ctx.make_expr(span, HirType::I64, HirExprKind::IntLiteral(0));
    ctx.make_expr(
        span,
        HirType::Range(Box::new(HirType::I64)),
        HirExprKind::RangeBinary(axle_hir::HirRangeBinary {
            inclusive: false,
            lo: Box::new(lo),
            hi: Box::new(len),
            signedness: axle_hir::RangeSignedness::default(),
        }),
    )
}

/// `<array>[__for_index]`, through the same producer a written `arr[i]` goes
/// through, so it inherits that access's bounds verdict and element ownership.
fn index_element(
    ctx: &mut LowerCtx,
    iter: &IterSource,
    index_local: LocalId,
    span: Span,
) -> HirExpr {
    let receiver = iter.read(ctx, span);
    let idx = ctx.make_expr(span, HirType::I64, HirExprKind::Local(index_local));
    crate::hir_builder::expr::mem::collections::index_of_lowered(ctx, receiver, idx, span)
}

/// Allocate and register a compiler-written local. The `__` prefix is the
/// reserved one (`naming::is_internal`), so nothing that reports on user
/// bindings names it.
fn declare_synthetic(ctx: &mut LowerCtx, name: &str, ty: &HirType, span: Span) -> LocalId {
    let id = ctx.alloc_local_id();
    ctx.push_local(id, name, ty.clone(), span);
    id
}

/// `let <name> : <ty> = <init>;`
fn let_stmt(
    local: LocalId,
    name: &str,
    ty: &HirType,
    init: Option<HirExpr>,
    span: Span,
) -> HirStmt {
    HirStmt::new(
        HirStmtKind::VariableDecl(axle_hir::HirVariableDecl {
            local,
            name: name.to_string(),
            ty: ty.clone(),
            init,
            mutability: axle_ast::Mutability::Const,
        }),
        span,
    )
}

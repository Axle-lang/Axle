//! The typed-array constructor `T[count](value)`.
//!
//! Routes between three shapes by the place it is written into
//! ([`ArrayRepeatSlot`]): an inline `T[N]` place becomes its N elements, a
//! small side-effect-free scalar fill is promoted to a stack `ArrayInit`, and
//! everything else is an `ArrayRepeat` node that `alloc_routing` places on the
//! heap.

use axle_common::limits::{STACK_ARRAY_BYTES_THRESHOLD, STACK_ARRAY_MAX_COUNT};
use axle_diagnostics::Span;
use axle_hir_core::ty::{ArraySize, HirType};
use axle_hir_core::verdict::{FillElision, HirAllocStrategy};

use axle_ast::expression::{Expression as AstExpression, ExpressionKind};
use axle_hir::build::{refresh_subtree_ids, NodeBuilder};
use axle_hir::expr::{HirExpr, HirExprKind};

use crate::error::SemanticError;
use crate::hir_builder::ctx::LowerCtx;
use crate::hir_builder::expr::{coerce, convert_expression};

/// The place a `T[count](value)` initialiser is written into, as the
/// initialiser must see it.
///
/// The place decides whether there is a buffer at all, and only the enclosing
/// declaration knows what the place is — the constructor itself cannot tell an
/// inline field from a dynamic one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ArrayRepeatSlot {
    /// No declared place: the value's own shape is the answer, and the
    /// small-literal promotion below is free to choose it.
    Free,
    /// A dynamic `T[]` place, whose free and bounds check read a
    /// `[capacity | length]` header the buffer must therefore carry.
    Header,
    /// A static `T[N]` place — storage the enclosing object or frame already
    /// holds. There is nothing to allocate and nothing to free: the
    /// initialiser must become those N elements.
    Inline { count: u64 },
}

/// Lower the typed-array constructor `T[count]` (zero-init) or
/// `T[count](value)` (explicit fill). The parser synthesises a
/// language-default value when the explicit-fill form is omitted, so
/// sema receives a uniform `(value, count)` shape regardless of which
/// surface form the user wrote.
///
/// `count` must be a non-negative integer literal — sema records it on
/// the static-size field of the resulting type so codegen can both
/// size the malloc and emit a fill loop without re-deriving the bound.
///
/// When `count` is a small literal AND the element is a primitive
/// AND `value` is side-effect-free, we emit
/// `HirExprKind::ArrayInit(vec![value; count])` instead.
/// That routes through the existing literal-array path, which
/// codegen lowers as an entry-block `alloca` — no `malloc`, no
/// memset. The heap path stays the default for big / dynamic /
/// non-primitive arrays so `bool[2_000_000]` still survives
/// the 1 MiB Windows stack.
pub(crate) fn array_repeat(
    ctx: &mut LowerCtx,
    value: &AstExpression,
    count: &AstExpression,
    span: Span,
) -> HirExpr {
    array_repeat_with_target(ctx, value, count, None, ArrayRepeatSlot::Free, span)
}

/// `array_repeat` with the declared element type threaded in as the
/// fill value's target (e.g. `f32` from a `let a : f32[N] = f32[N]`
/// declaration). The element type of `f32[N]` is named explicitly, but
/// the parser synthesises the default fill as a bare literal (`0.0`,
/// which defaults to `f64`); without the hint the inferred element
/// type would be that literal's default, not the declared one, so a
/// narrower element annotation (`f32`, `i8`, `i16`) tripped a spurious
/// `f64* vs f32` / width mismatch. Threading the target re-types the
/// fill literal to the declared element so the constructor's type
/// matches the slot. Restricted to a literal fill: a non-literal value
/// keeps its own type, so a genuine `f32[N](someF64Expr)` mismatch is
/// still diagnosed downstream.
pub(crate) fn array_repeat_with_target(
    ctx: &mut LowerCtx,
    value: &AstExpression,
    count: &AstExpression,
    target_elem: Option<&HirType>,
    slot: ArrayRepeatSlot,
    span: Span,
) -> HirExpr {
    array_repeat_impl(ctx, value, count, target_elem, slot, span)
}

/// The body behind [`array_repeat_with_target`].
///
/// `slot` decides what the initialiser *is*, and an
/// [`ArrayRepeatSlot::Header`] place forces the heap-with-header dynamic-array
/// layout: stack promotion is bypassed and the resulting `ArrayRepeat` node
/// carries `headered = true` for `alloc_routing` + codegen to read. That is
/// what a store into a dynamic `T[]` slot needs — a class or struct field, or
/// any place whose free and bounds check assume the `[ capacity | length ]`
/// header. Without it an inline `T[N]` is a headerless (often stack-promoted,
/// so also dangling) buffer freed as if it were headered, at `ptr - 16`: heap
/// corruption. An [`ArrayRepeatSlot::Inline`] place takes the opposite road,
/// through [`fill_inline_place`].
fn array_repeat_impl(
    ctx: &mut LowerCtx,
    value: &AstExpression,
    count: &AstExpression,
    target_elem: Option<&HirType>,
    slot: ArrayRepeatSlot,
    span: Span,
) -> HirExpr {
    // The declared element types the fill, so `-5` into an `i64[N]` is an `i64`
    // and the buffer is laid out with the stride the slot indexes it by.
    let hir_value = match target_elem {
        Some(_) => coerce::into_slot::lower_scalar_constant(ctx, value, target_elem),
        None => convert_expression(ctx, value),
    };
    let hir_count = convert_expression(ctx, count);
    let elem_ty = hir_value.ty.clone();

    let int_count = match &count.kind {
        ExpressionKind::IntLiteral(n) if *n >= 0 => Some(*n as u64),
        _ => None,
    };
    if int_count.is_none() {
        ctx.err(SemanticError::array_repeat_non_const(span));
    }

    // An inline place is not a buffer at all: `T[N]` storage already exists
    // where the value lands, so the initialiser becomes its N elements. Only
    // the matching count is filled — a count that does not name the place's own
    // size is a type mismatch for the assignment to report, not a fill.
    if let ArrayRepeatSlot::Inline { count: places } = slot {
        if int_count == Some(places) {
            return fill_inline_place(ctx, &hir_value, elem_ty, places, span);
        }
    }

    // A `headered` store into a dynamic `T[]` slot must stay on the
    // heap-with-header path: a stack-promoted buffer carries no header and
    // dangles once its frame pops, so the field's `FreeArray` at `ptr - 16`
    // would corrupt the heap. Skip the promotion entirely for it.
    if slot != ArrayRepeatSlot::Header {
        if let Some(c) = int_count {
            if let Some(elem_bytes) = elem_ty.storage_size_bytes() {
                // Saturating mul: if the multiplication overflows u64 (only
                // possible for absurd `count` values the `STACK_ARRAY_MAX_COUNT`
                // check rejects anyway), the saturated `u64::MAX` exceeds the
                // threshold and falls through to the heap path. Never UB.
                let total = elem_bytes.saturating_mul(c);
                if c <= STACK_ARRAY_MAX_COUNT
                    && total <= STACK_ARRAY_BYTES_THRESHOLD
                    && is_side_effect_free(&hir_value)
                {
                    // Each element is a clone re-stamped by `refresh_subtree_ids`:
                    // a bare clone repeated `c` times would alias one `HirNodeId`,
                    // and node-id uniqueness underpins codegen's per-node caches
                    // and the identity-keyed analyses.
                    let elements = (0..c)
                        .map(|_| {
                            let mut e = hir_value.clone();
                            refresh_subtree_ids(&mut e, ctx.node_ids());
                            e
                        })
                        .collect::<Vec<_>>();
                    return ctx.make_expr(
                        span,
                        HirType::Array {
                            elem: Box::new(elem_ty),
                            size: ArraySize::Static(c),
                        },
                        HirExprKind::ArrayInit(elements),
                    );
                }
            }
        }
    }

    // Heap-backed fallback. A `headered` buffer carries the `[capacity|length]`
    // header a dynamic `T[]` is defined by, so it takes that type — the same one
    // `[a, b, c]` takes, which is what lets `w.length` answer. Headerless, the
    // answer is the owning pointer `HeapOwned<elem>`; there is no length to read.
    let headered = slot == ArrayRepeatSlot::Header;
    let ty = if headered {
        HirType::Array {
            elem: Box::new(elem_ty),
            size: ArraySize::Dynamic,
        }
    } else {
        HirType::HeapOwned(Box::new(elem_ty))
    };
    ctx.make_expr(
        span,
        ty,
        HirExprKind::ArrayRepeat {
            value: Box::new(hir_value),
            count: Box::new(hir_count),
            fill_elision: FillElision::Written,
            strategy: HirAllocStrategy::default(),
            // Stamped by `alloc_routing` alongside `strategy`; unresolved
            // until then.
            fill_byte: None,
            headered,
            count_proof: Default::default(),
            data_init: Default::default(),
        },
    )
}

/// `T[N](v)` written into a static `T[N]` place: build the place's own N
/// elements, so nothing is allocated and nothing is freed.
///
/// The place is storage the enclosing object or frame already holds — a class
/// or struct field, whose layout the declaration fixed. A buffer pointer cannot
/// occupy it: the write would land over the place's first bytes while every
/// `place[i]` kept addressing the place, and the buffer it came from would
/// outlive nothing. Elements are the one shape that fits, which is exactly what
/// an array literal `[v, v, …]` already produces for such a place, at any N.
///
/// **Only a side-effect-free fill qualifies.** The elements are N copies of one
/// lowered value, and repeating that value is N evaluations where the author
/// wrote one — a difference no later pass can see. A fill that reads or calls is
/// therefore refused, with a diagnostic naming the loop that says what it means,
/// rather than quietly run N times or quietly allocated and stored as a pointer.
fn fill_inline_place(
    ctx: &mut LowerCtx,
    value: &HirExpr,
    elem_ty: HirType,
    count: u64,
    span: Span,
) -> HirExpr {
    if !is_side_effect_free(value) {
        let pretty = ctx.pretty_type(&elem_ty);
        ctx.err(SemanticError::inline_array_place_needs_constant_fill(
            count, &pretty, span,
        ));
        // The place's fill is refused, so the value has no shape to be built
        // in. `Error` absorbs the enclosing assignment's type comparison rather
        // than reporting the same expression a second time as a mismatch.
        return ctx.make_expr(span, HirType::Error, HirExprKind::Error);
    }
    // Each element is a fresh clone with its own node-id range: a shared
    // `HirNodeId` across N elements breaks codegen's per-node caches and the
    // identity-keyed sema analyses.
    let elements = (0..count)
        .map(|_| {
            let mut e = value.clone();
            refresh_subtree_ids(&mut e, ctx.node_ids());
            e
        })
        .collect::<Vec<_>>();
    ctx.make_expr(
        span,
        HirType::Array {
            elem: Box::new(elem_ty),
            size: ArraySize::Static(count),
        },
        HirExprKind::ArrayInit(elements),
    )
}

/// Conservative purity check for the fill value. We only clone an
/// expression at sema time when re-evaluating it `N` times would
/// observe the same side effects (= none). Anything that calls a
/// function or reads a mutable binding falls through to the heap
/// path so semantics stay byte-for-byte equivalent.
fn is_side_effect_free(expr: &HirExpr) -> bool {
    matches!(
        expr.kind,
        HirExprKind::IntLiteral(_)
            | HirExprKind::FloatLiteral(_)
            | HirExprKind::BoolLiteral(_)
            | HirExprKind::CharLiteral(_)
            | HirExprKind::NullLiteral
    )
}

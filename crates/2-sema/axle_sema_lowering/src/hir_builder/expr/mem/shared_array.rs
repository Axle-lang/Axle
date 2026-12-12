//! `s[i]`, `s[i] = v`, `s.length` on a `Shared<T[]>` — the array the handle
//! holds, lent for one access.
//!
//! The handle addresses the array's `[capacity | length]` header, with the
//! refcount header in front of it, so the array is not the handle: an index
//! through the handle would read the header as data. `HirType::peel_indexable`
//! therefore refuses `Shared<T[]>`, and each reader that takes one asks here
//! for a [`CastKind::SharedArrayPayload`] view typed as the array — the pointer
//! every array reader expects. A reader that does not ask stays a type error,
//! never a wrong address.
//!
//! The view is never bound: it is built at the reader and consumed there, so
//! no binding of array type ever holds it and no teardown releases it. The
//! handle's count is the one that keeps the array alive.

use axle_common::limits;
use axle_hir_core::ops::CastKind;
use axle_hir_core::ty::{ArraySize, HirType, ScalarSignedness};

use axle_hir::expr::{HirCastExpr, HirExpr, HirExprKind};
use axle_hir::program::{HirProgram, HirTypeDef};

use crate::hir_builder::ctx::LowerCtx;

/// The array `receiver` holds when it is a `Shared<T[]>` handle; `receiver`
/// unchanged otherwise.
pub(crate) fn array_view(ctx: &mut LowerCtx, receiver: HirExpr) -> HirExpr {
    let HirType::HeapShared(payload) = &receiver.ty else {
        return receiver;
    };
    if !payload.is_dynamic_array() {
        return receiver;
    }
    let array = (**payload).clone();
    let span = receiver.span;
    ctx.make_expr(
        span,
        array.clone(),
        HirExprKind::Cast(HirCastExpr {
            signedness: ScalarSignedness::default(),
            expr: Box::new(receiver),
            to: array,
            kind: CastKind::SharedArrayPayload,
            narrowing_fit: Default::default(),
        }),
    )
}

/// Whether an element of type `ty` asks for more alignment than a shared
/// array's elements have.
///
/// The shared allocator aligns its payload to `SHARED_ALLOC_ALIGN`, and the
/// `[capacity | length]` header in front of the elements is that size too, so
/// the elements sit at that alignment and no more. The one value that asks for
/// more is a SIMD vector wider than it — directly, or inside a struct, a tuple
/// or a fixed array laid out inline.
pub(crate) fn element_over_aligned(program: &HirProgram, ty: &HirType) -> bool {
    let over = |t: &HirType| element_over_aligned(program, t);
    match ty {
        HirType::Vec { elem, lanes } => elem
            .storage_size_bytes()
            .and_then(|bytes| bytes.checked_mul(u64::from(*lanes)))
            .is_some_and(|bytes| bytes > limits::SHARED_ALLOC_ALIGN as u64),
        HirType::Array {
            elem,
            size: ArraySize::Static(_),
        } => over(elem),
        HirType::Tuple(items) => items.iter().any(over),
        HirType::User(id) => match program.type_def(*id) {
            HirTypeDef::Struct { fields, .. } => fields.iter().any(|f| over(&f.ty)),
            HirTypeDef::Class { .. }
            | HirTypeDef::Exception { .. }
            | HirTypeDef::Trait { .. }
            | HirTypeDef::Enum { .. }
            | HirTypeDef::Alias { .. } => false,
        },
        // A trait object is a pointer whatever its arguments name: nothing of
        // the argument's layout is stored in the slot.
        HirType::TraitObject { .. } => false,
        HirType::Bounded { .. }
        | HirType::I8
        | HirType::I16
        | HirType::I32
        | HirType::I64
        | HirType::U8
        | HirType::U16
        | HirType::U32
        | HirType::U64
        | HirType::F32
        | HirType::F64
        | HirType::Bool
        | HirType::Char
        | HirType::Unit
        | HirType::String
        | HirType::Array { .. }
        | HirType::ArenaRef(..)
        | HirType::HeapOwned(_)
        | HirType::HeapShared(_)
        | HirType::HeapWeak(_)
        | HirType::Borrow(_)
        | HirType::Function(_)
        | HirType::Future(_)
        | HirType::Nullable(_)
        | HirType::Range(_)
        | HirType::Ptr(_)
        | HirType::TypeParam(_)
        | HirType::Error => false,
    }
}

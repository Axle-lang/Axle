//! Return-type lookup helpers for resolved call targets.

use axle_hir::{builtins, FunctionId, HirCallTarget, HirType, HirTypeDef, VectorOp, VectorShape};

use crate::hir_builder::ctx::LowerCtx;

/// Best-effort lookup of a call's return type.
///
/// For a `Function(id)` target we read `program.functions[id]`
/// directly. This works as long as the callee has already been
/// lowered — i.e. in program order it sits before the call site.
/// Forward references (calling a function declared later) still
/// land on `Unit`; sharpening those is a later pass that
/// precomputes signatures.
///
/// A total, exhaustive `HirCallTarget` classifier by design (CONV-003):
/// the current sole caller (`free_function::function_call`) only produces
/// `Function` / `Builtin` / `Import` targets, but every other variant is
/// typed here too so the helper stays the one SSOT for "return type of a
/// resolved target" — a new caller (or a routing change) gets the right
/// type without adding an arm, and the `Method` / `TraitMethod` sites that
/// compute their type inline stay checkable against this table.
pub(crate) fn resolve_return_type(ctx: &LowerCtx, target: &HirCallTarget) -> HirType {
    match target {
        // Prefer the pre-registered signature (populated by
        // `preregister_signatures` between pass 1 and pass 3), then
        // fall back to the live `program.functions` table for callees
        // the pre-pass didn't see. Lets forward references resolve to
        // their real return type instead of the `Unit` placeholder.
        HirCallTarget::Function(id) => fn_return_type(ctx, *id),
        // `HirTypeDef::Class.methods` is a `Vec<FunctionId>` indexed by
        // `MethodId.0`, so the method's return type is one O(1) lookup.
        HirCallTarget::Method { class, method } => match ctx.program.type_def(*class) {
            HirTypeDef::Class { methods, .. } | HirTypeDef::Exception { methods, .. } => methods
                .get(method.0 as usize)
                .map(|fid| fn_return_type(ctx, *fid))
                .unwrap_or(HirType::Unit),
            _ => HirType::Unit,
        },
        // The trait contract's `methods[method_index]` carries the
        // declared return type — the call types by the contract, not by
        // any one implementing class body.
        HirCallTarget::TraitMethod {
            trait_id,
            method_index,
        } => match ctx.program.type_def(*trait_id) {
            HirTypeDef::Trait { methods, .. } => methods
                .get(*method_index as usize)
                .map(|m| m.return_type.clone())
                .unwrap_or(HirType::Unit),
            _ => HirType::Unit,
        },
        HirCallTarget::Builtin(id) => builtins::return_type_for(*id).unwrap_or(HirType::Unit),
        HirCallTarget::Constructor(ty_id) => HirType::User(*ty_id),
        HirCallTarget::VectorBuiltin { shape, op } => vector_builtin_return_type(*shape, *op),
        // An indirect call types by the callee value's `FunctionSig`
        // return type (stamped on its `HirType::Function`).
        HirCallTarget::Indirect(callee) => match &callee.ty {
            HirType::Function(sig) => (*sig.return_type).clone(),
            _ => HirType::Unit,
        },
        HirCallTarget::Import(_) => HirType::Unit,
    }
}

/// Return type of a SIMD vector builtin given its lane shape and op.
///
/// Single source of truth for per-op result shape — `make_vec_call`
/// (the lowering factory) routes through here so the stamped call type
/// and codegen emission cannot drift apart.
///
/// `Splat` / `Load` / `Fma` / `Select` / `Shuffle` /
/// `LiteralConstruct` produce `shape.vec()`; `Insert` likewise yields a
/// new `shape.vec()`. `Sum` / `Max` / `Min` reduce to the lane scalar,
/// as does `Extract` (the lane scalar it pulls out). `Store` returns
/// `Unit`. `Movemask` packs into the shape's mask word (`i32`, or `i64`
/// above 32 lanes). A lane-wise comparison (`Eq`, `Lt`, `Gt`)
/// produces the
/// integer-mask shape (`shape.integer_mask().vec()`) — for float lanes
/// that is the bit-equivalent integer vector (`f32xN` → `i32xN`),
/// matching codegen's `sext` destination in
/// `axle_codegen::hir_codegen::vector_builtins::cmp`, since `sext`
/// into a float vector is illegal IR.
pub(crate) fn vector_builtin_return_type(shape: VectorShape, op: VectorOp) -> HirType {
    match op {
        VectorOp::Splat
        | VectorOp::Load
        | VectorOp::Fma
        | VectorOp::Select
        | VectorOp::Shuffle
        | VectorOp::LiteralConstruct
        | VectorOp::Insert => shape.vec(),
        VectorOp::Eq | VectorOp::Lt | VectorOp::Gt => shape.integer_mask().vec(),
        VectorOp::Sum | VectorOp::Max | VectorOp::Min | VectorOp::Extract => {
            shape.elem.to_hir_type()
        }
        VectorOp::LaneMin
        | VectorOp::LaneMax
        | VectorOp::Abs
        | VectorOp::AddSaturating
        | VectorOp::SubSaturating
        | VectorOp::MulHigh
        | VectorOp::LeadingZeros
        | VectorOp::PopCount => shape.vec(),
        VectorOp::Convert { to } | VectorOp::Saturate { to } => {
            VectorShape::new(to, shape.lanes).vec()
        }
        VectorOp::Reinterpret { to } => to.vec(),
        VectorOp::Permute { lanes } => VectorShape::new(shape.elem, lanes).vec(),
        // A shape with no pair sums never passes sema's `dotPairs` check; the
        // operand shape stands in so a recovery node still has a type.
        VectorOp::DotPairs => shape.pair_sums().unwrap_or(shape).vec(),
        VectorOp::Store | VectorOp::StoreCompressed => HirType::Unit,
        VectorOp::Movemask | VectorOp::EqMovemask => {
            if shape.mask_word_bits() == 64 {
                HirType::I64
            } else {
                HirType::I32
            }
        }
    }
}

/// Call-site type of a function by [`FunctionId`].
///
/// `program.functions[fid].return_type` is the single source of
/// truth: pre-pass 1 (`preregister_ids`) pushes a placeholder
/// `HirFunction`; pre-pass 2 (`preregister_signatures`) overwrites
/// the slot's `return_type` with the resolved type.
///
/// An `async fn f() : T` call types as `Future<T>` — calling it
/// mints the async world's promise, it does not run the body. The
/// declaration side keeps the bare `T` (the body's `return e` is
/// checked against it), so the wrap lives here, at the one helper
/// every call-typing site goes through.
///
/// Falls back to `Unit` when the slot is missing — the caller is
/// expected to have already diagnosed the situation.
pub(crate) fn fn_return_type(ctx: &LowerCtx, id: FunctionId) -> HirType {
    let Some(f) = ctx.program.functions.get(id.0 as usize) else {
        return HirType::Unit;
    };
    if f.is_async {
        HirType::Future(Box::new(f.return_type.clone()))
    } else {
        f.return_type.clone()
    }
}

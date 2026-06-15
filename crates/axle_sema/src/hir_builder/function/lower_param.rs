//! Single-`Parameter` lowering helper shared by the function /
//! method / constructor entry points.

use crate::hir_builder::ctx::LowerCtx;
use crate::hir_builder::scope::{Symbol, SymbolKind};
use crate::hir_builder::types::resolve_type;
use axle_ast::declaration::Parameter;
use axle_hir::HirParameter;

/// Lower one AST `Parameter` into a `HirParameter` and register
/// it in the current scope frame. Shared by `convert`,
/// `convert_method`, and `convert_constructor`.
///
/// `mut` / `own` are recorded in `ownership` (calling convention,
/// no type wrapper). `Shared<T>` arrives as a regular type — sema's
/// type resolver lowers it to `HirType::HeapShared(T)` directly, so
/// nothing extra is needed here.
pub(in super::super) fn lower_param(ctx: &mut LowerCtx, p: &Parameter) -> HirParameter {
    let ty = resolve_type(ctx, &p.param_type, p.span);
    let id = ctx.alloc_param_id();
    // Duplicate parameter names in the same signature are rejected.
    // Emits one diagnostic per collision; the first occurrence keeps
    // the binding so references in the body resolve to a stable
    // ParamId (see the `is_duplicate` skip on `scope.declare` below).
    // Uses E0003 (duplicate declaration) so param collisions share a
    // code with other "same name twice" errors.
    let is_duplicate = ctx.fn_ctx.scope.has_in_top_frame(&p.name);
    if is_duplicate {
        ctx.err(crate::error::SemanticError::duplicate_parameter(
            &p.name, p.span,
        ));
    }
    // Parameters bind like `let`: mutable by default. Axle has no
    // by-reference parameter passing today — every callee receives a
    // local copy of the argument, so reassigning the parameter inside
    // the function does not leak back to the caller. Treating params
    // as mutable matches the natural digit-extraction / accumulator
    // patterns (`while (n > 0) { … n = n / 10; }`). `OwnershipKind`
    // still carries the calling convention; only the writeability of
    // the local copy is relaxed here.
    let mutability = axle_ast::Mutability::Mutable;
    // Skip the declaration on duplicate so the first occurrence
    // remains the canonical binding for the rest of the body —
    // otherwise the second param would silently overwrite it and
    // every reference to the name would resolve to a `ParamId` that
    // disagrees with the codegen ABI slot of the first occurrence.
    if !is_duplicate {
        ctx.fn_ctx.scope.declare(
            p.name.clone(),
            Symbol {
                kind: SymbolKind::Param(id),
                ty: ty.clone(),
                mutability,
            },
        );
    }
    HirParameter {
        id,
        name: p.name.clone(),
        ty,
        ownership: p.ownership,
        span: p.span,
        // `noalias` is a source annotation, carried here and
        // preserved by `param_abi_attrs::run`; the rest of
        // `abi_attrs` is type-derived by that same pass.
        abi_attrs: axle_hir::ParamAbiAttrs {
            noalias: p.noalias,
            ..Default::default()
        },
        ..Default::default()
    }
}

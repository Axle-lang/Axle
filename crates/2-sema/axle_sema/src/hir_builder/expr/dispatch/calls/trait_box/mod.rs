//! Value→trait box coercion (§5.11.5).
//!
//! A header-less value can *satisfy* a trait bound, but a trait-typed slot
//! wants a pointer whose leading `__type_id` word selects the concrete body
//! (codegen's `trait_dispatch` reads that word off the receiver). A primitive
//! (`i32`, `f64`, …) and a **value type** (a `struct` / `enum`, both stored
//! inline with no RTTI header) have no such word. This module bridges the gap
//! **additively** — class→trait assignability and `trait_dispatch.rs` are
//! untouched.
//!
//! When such a value flows into a trait-typed slot and its type satisfies the
//! trait, [`try_box_coercion`] wraps the argument in a freshly synthesised
//! one-field *box class*:
//!
//! * the box lays its single field after the `__type_id` header like any
//!   class, so its RTTI tag sits at offset 0 (the shape `trait_dispatch`
//!   loads);
//! * a synthesised ctor stores the value into the field;
//! * one *unbox shim* per trait method loads the field and tail-calls the
//!   concrete body — a primitive's `impl Self` value-self body, or the
//!   struct/enum's inherent method / grafted trait default — passing the
//!   receiver in the shape that body's own `self` slot declares (a pointer
//!   `&self.value` for a struct/default body, the value itself for a
//!   primitive or by-value enum receiver);
//! * the box is recorded in [`axle_hir::HirProgram::trait_box_rows`] so
//!   `hir_analyses::trait_box_synth` can materialise the
//!   `trait_dispatch_rows[(trait, box_class)]` dispatch row.
//!
//! The wrap is a `HeapAlloc` typed `HeapOwned<box>`; the escape analysis
//! demotes it to a stack box when the value does not escape, and keeps it on
//! the heap — freed once by the ordinary owned-object drop machinery — when it
//! does. No new `HirExprKind` is introduced.

mod synth;

use crate::hir_builder::ctx::LowerCtx;
use axle_hir::{
    HirAllocStrategy, HirAllocation, HirExpr, HirExprKind, HirType, HirTypeDef, TypeId,
};

/// How a boxed value's shim resolves and calls the concrete trait body.
pub(super) enum BoxKind {
    /// A primitive with an `impl Self` value-self body per trait method.
    Primitive,
    /// A `struct` / `enum` value whose inherent methods (or grafted trait
    /// defaults) satisfy the trait. Carries the value type's own id.
    ValueType(TypeId),
}

/// A header-less value that can be boxed to reach a trait-typed slot.
pub(super) struct Boxable {
    /// Type stored in the box's single field (the value itself).
    pub(super) field_ty: HirType,
    /// Distinguishes how each shim resolves and calls the concrete body.
    pub(super) kind: BoxKind,
    /// Identifier-safe tag naming the box class (`i32`, or the type name).
    pub(super) tag: String,
}

/// If `arg` is a header-less value flowing into a trait-typed parameter `pty`
/// whose type satisfies the trait, box it: replace `arg` with a
/// `HeapOwned<box>` allocation carrying the value, and return `true` so the
/// caller skips the ordinary assignability / widening path. Returns `false`
/// (leaving `arg` untouched) for every other shape.
pub(crate) fn try_box_coercion(ctx: &mut LowerCtx, arg: &mut HirExpr, pty: &HirType) -> bool {
    let HirType::User(trait_id) = *pty else {
        return false;
    };
    if !matches!(ctx.program.type_def(trait_id), HirTypeDef::Trait { .. }) {
        return false;
    }
    let Some(boxable) = classify(ctx, trait_id, &arg.ty) else {
        return false;
    };

    let box_id = get_or_synth_box(ctx, trait_id, &boxable);
    let span = arg.span;
    // Move the value operand out behind a placeholder; `inner` keeps its own
    // node id. The wrapping `HeapAlloc` gets a FRESH id — reusing the operand's
    // would make two distinct nodes share one identity and corrupt any id-keyed
    // analysis (escape sets, per-node caches).
    let inner = std::mem::replace(arg, HirExpr::error(arg.id, span, boxable.field_ty.clone()));
    *arg = HirExpr {
        id: ctx.alloc_hir_node_id(),
        span,
        ty: HirType::HeapOwned(Box::new(HirType::User(box_id))),
        kind: HirExprKind::HeapAlloc(HirAllocation {
            ctor: Default::default(),
            ty: box_id,
            args: vec![inner],
            strategy: HirAllocStrategy::default(),
            unwind: Default::default(),
        }),
    };
    true
}

/// Classify `arg_ty` as a boxable value for `trait_id`, or `None` when it is
/// not one. A class flowing into a trait slot keeps the zero-cost class→trait
/// path and is never boxed here.
fn classify(ctx: &LowerCtx, trait_id: TypeId, arg_ty: &HirType) -> Option<Boxable> {
    // Primitive path: a trivially-copyable scalar with an `impl Self` body.
    if is_boxable_primitive(arg_ty) && has_impl_self(ctx, trait_id, arg_ty) {
        return Some(Boxable {
            field_ty: arg_ty.clone(),
            kind: BoxKind::Primitive,
            tag: prim_tag(arg_ty).to_string(),
        });
    }
    // Value-type path: a struct / enum that implements the trait and copies
    // safely into the box (no owned resource, so no double-free / dangling).
    if let HirType::User(vid) = *arg_ty {
        if value_type_boxable(ctx, vid, trait_id) {
            return Some(Boxable {
                field_ty: HirType::User(vid),
                kind: BoxKind::ValueType(vid),
                tag: type_name_of(ctx, vid),
            });
        }
    }
    None
}

/// `true` for a **trivially-copyable** scalar that can be wrapped in a box.
/// The box ctor does a plain field store, so only a value type the box can
/// own by copy is safe to box: `String` is excluded because the box copies
/// just the pointer and carries no destructor. A `User` / pointer / array /
/// tuple type is excluded here (the value-type path handles struct/enum).
fn is_boxable_primitive(ty: &HirType) -> bool {
    matches!(
        ty,
        HirType::I8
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
    )
}

/// `true` when struct / enum `vid` implements `trait_id` (directly or through
/// a supertrait) and copies safely into a box — every field / payload is a
/// trivially-copyable scalar, so the box's plain field copy owns no resource
/// and needs no destructor. A value type carrying an owned resource is not
/// boxed (it would risk a double-free on the box copy); it falls through to
/// the ordinary assignability path, which rejects the non-class→trait slot.
fn value_type_boxable(ctx: &LowerCtx, vid: TypeId, trait_id: TypeId) -> bool {
    ctx.program
        .value_type_trait_closure(vid)
        .contains(&trait_id)
        && is_copy_safe_value(ctx, vid)
}

/// `true` when every field (struct) / variant payload (enum) of value type
/// `vid` is a trivially-copyable scalar, so a plain copy into the box owns no
/// heap resource.
fn is_copy_safe_value(ctx: &LowerCtx, vid: TypeId) -> bool {
    match ctx.program.type_def(vid) {
        HirTypeDef::Struct { fields, .. } => fields.iter().all(|f| is_boxable_primitive(&f.ty)),
        HirTypeDef::Enum { variants, .. } => variants
            .iter()
            .all(|v| v.fields.iter().all(is_boxable_primitive)),
        HirTypeDef::Class { .. }
        | HirTypeDef::Exception { .. }
        | HirTypeDef::Trait { .. }
        | HirTypeDef::Alias { .. } => false,
    }
}

/// Short, identifier-safe tag for a boxable primitive — names the box class.
fn prim_tag(ty: &HirType) -> &'static str {
    match ty {
        HirType::I8 => "i8",
        HirType::I16 => "i16",
        HirType::I32 => "i32",
        HirType::I64 => "i64",
        HirType::F32 => "f32",
        HirType::F64 => "f64",
        HirType::Bool => "bool",
        HirType::Char => "char",
        _ => "prim",
    }
}

/// `true` when the trait has an `impl Self` value-self body for `prim`.
fn has_impl_self(ctx: &LowerCtx, trait_id: TypeId, prim: &HirType) -> bool {
    ctx.program
        .impl_self_methods
        .iter()
        .any(|m| m.trait_id == trait_id && &m.receiver == prim)
}

/// Name of a trait / class / struct / enum type id, falling back to a
/// placeholder so a degenerate program never panics during synthesis.
fn type_name_of(ctx: &LowerCtx, id: TypeId) -> String {
    match ctx.program.type_def(id) {
        HirTypeDef::Trait { name, .. }
        | HirTypeDef::Class { name, .. }
        | HirTypeDef::Exception { name, .. }
        | HirTypeDef::Struct { name, .. }
        | HirTypeDef::Enum { name, .. } => name.clone(),
        HirTypeDef::Alias { name, .. } => name.clone(),
    }
}

/// The box class for `(trait, value_ty)`, synthesising it (class + ctor +
/// unbox shims + recorded dispatch row) on first use and reusing the cached
/// one afterwards.
fn get_or_synth_box(ctx: &mut LowerCtx, trait_id: TypeId, boxable: &Boxable) -> TypeId {
    if let Some(row) = ctx
        .program
        .trait_box_rows
        .iter()
        .find(|r| r.trait_id == trait_id && r.value_ty == boxable.field_ty)
    {
        return row.box_class;
    }
    synth::synth_box(ctx, trait_id, boxable)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_is_boxable_primitive_accepts_trivially_copyable_scalars() {
        for ty in [
            HirType::I8,
            HirType::I32,
            HirType::I64,
            HirType::F64,
            HirType::Bool,
            HirType::Char,
        ] {
            assert!(is_boxable_primitive(&ty), "{ty:?} should be boxable");
        }
    }

    #[test]
    fn test_is_boxable_primitive_rejects_string_and_aggregates() {
        // The box copies only the string pointer and has no destructor, so an
        // escaping boxed string would be a use-after-free — excluded. A class
        // reaches a trait slot through the zero-cost class→trait path.
        for ty in [
            HirType::String,
            HirType::User(TypeId::new(3)),
            HirType::Unit,
            HirType::HeapOwned(Box::new(HirType::I32)),
        ] {
            assert!(!is_boxable_primitive(&ty), "{ty:?} must not be boxable");
        }
    }

    #[test]
    fn test_prim_tag_is_identifier_safe_and_distinct() {
        assert_eq!(prim_tag(&HirType::I32), "i32");
        assert_eq!(prim_tag(&HirType::F64), "f64");
        assert_ne!(prim_tag(&HirType::I32), prim_tag(&HirType::I64));
    }
}

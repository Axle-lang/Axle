//! Value→trait box coercion — and the inventory of boxes the declarations imply.
//!
//! A header-less value can *satisfy* a trait bound, but a trait-typed slot wants a
//! pointer whose leading `__type_id` word selects the concrete body (codegen's
//! `trait_dispatch` reads that word off the receiver). A primitive (`i32`, `f64`, …)
//! and a **value type** (a `struct` / `enum`, stored inline with no RTTI header)
//! have no such word. This module bridges the gap **additively** — class→trait
//! assignability and `trait_dispatch.rs` are untouched.
//!
//! When such a value flows into a trait-typed slot and its type satisfies the
//! trait, [`try_box_coercion`] wraps the argument in a freshly synthesised
//! one-field *box class*: the box lays its field after the `__type_id` header like
//! any class, a synthesised ctor stores the value into it, and one *unbox shim* per
//! trait method loads the field and tail-calls the concrete body — passing the
//! receiver in the shape that body's own `self` slot declares (a pointer
//! `&self.value` for a struct/default body, the value itself for a primitive or
//! by-value enum receiver). The box is recorded in
//! [`axle_hir::HirProgram::trait_box_rows`] so `hir_analyses::trait_box_synth` can
//! materialise the `trait_dispatch_rows[(trait, box_class)]` dispatch row.
//!
//! The wrap is a `HeapAlloc` typed `HeapOwned<box>`; escape analysis demotes it to a
//! stack box when the value does not escape, and keeps it on the heap — freed by the
//! ordinary owned-object drop machinery — when it does. No new `HirExprKind` is
//! introduced.
//!
//! # A box per declared pair, not per coercion site
//!
//! Every function body that writes `x.m()` on a trait-typed `x` lowers the same
//! `TraitMethod` call, and codegen resolves it against the trait's dispatch rows
//! whether or not a value ever flows into that trait — so a `(trait, value)` pair
//! nothing coerces into would leave a live call with an empty row and abort codegen.
//! [`synth_declared_boxes`] therefore mints one box for every *declared*
//! `(trait, value)` pair once every crate has been lowered, off [`boxable_shape`].
//! That box holds no object unless a coercion site allocates it, so widening the
//! inventory past the coercion sites is inert at runtime and makes the dispatch row
//! a fact about the program's types rather than about which conversions happen to be
//! reachable.

mod synth;

use std::mem;

use axle_hir::{
    HirAllocStrategy, HirAllocation, HirExpr, HirExprKind, HirType, HirTypeDef, TypeId,
};

use crate::hir_builder::ctx::LowerCtx;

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
    // A bare trait reference and a trait application name the same contract:
    // the box is the value's, and its dispatch row is keyed on the declaration
    // either way.
    let trait_id = match pty {
        HirType::User(trait_id) | HirType::TraitObject { trait_id, .. } => *trait_id,
        _ => return false,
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
    let inner = mem::replace(arg, HirExpr::error(arg.id, span, boxable.field_ty.clone()));
    *arg = HirExpr {
        id: ctx.alloc_hir_node_id(),
        span,
        ty: HirType::HeapOwned(Box::new(HirType::User(box_id))),
        kind: HirExprKind::HeapAlloc(HirAllocation {
            ctor: Default::default(),
            ctor_fid: None,
            ty: box_id,
            args: vec![inner],
            strategy: HirAllocStrategy::default(),
            unwind: Default::default(),
            escape: Default::default(),
        }),
    };
    true
}

/// The box shape for `(trait_id, arg_ty)` from the **declaration** alone: a
/// primitive with an `impl Self` body for the trait, or a struct / enum naming
/// the trait in its `implements` closure. Whether a coercion site exists, and
/// whether a copy of the value is safe, are both [`classify`]'s questions — a
/// declared pair gets its box either way.
fn boxable_shape(ctx: &LowerCtx, trait_id: TypeId, arg_ty: &HirType) -> Option<Boxable> {
    // Primitive path: a trivially-copyable scalar with an `impl Self` body.
    if arg_ty.is_value_primitive() && has_impl_self(ctx, trait_id, arg_ty) {
        return Some(Boxable {
            field_ty: arg_ty.clone(),
            kind: BoxKind::Primitive,
            tag: prim_tag(arg_ty).to_string(),
        });
    }
    // Value-type path: a struct / enum that names the trait.
    if let HirType::User(vid) = *arg_ty {
        if ctx
            .program
            .value_type_trait_closure(vid)
            .contains(&trait_id)
        {
            return Some(Boxable {
                field_ty: HirType::User(vid),
                kind: BoxKind::ValueType(vid),
                tag: type_name_of(ctx, vid),
            });
        }
    }
    None
}

/// [`boxable_shape`] plus the gate a **coercion** needs: the value is copied
/// into the box, and the box owns no destructor for that copy, so a struct /
/// enum carrying an owned resource would be freed twice (or dangle) and is
/// refused. A primitive copies trivially, so the gate never applies to it, and
/// a class flowing into a trait slot keeps the zero-cost class→trait path.
fn classify(ctx: &LowerCtx, trait_id: TypeId, arg_ty: &HirType) -> Option<Boxable> {
    let boxable = boxable_shape(ctx, trait_id, arg_ty)?;
    if matches!(&boxable.kind, BoxKind::ValueType(vid) if !is_copy_safe_value(ctx, *vid)) {
        return None;
    }
    Some(boxable)
}

/// `true` when every field (struct) / variant payload (enum) of value type
/// `vid` is a trivially-copyable scalar, so a plain copy into the box owns no
/// heap resource.
fn is_copy_safe_value(ctx: &LowerCtx, vid: TypeId) -> bool {
    match ctx.program.type_def(vid) {
        HirTypeDef::Struct { fields, .. } => fields.iter().all(|f| f.ty.is_value_primitive()),
        HirTypeDef::Enum { variants, .. } => variants
            .iter()
            .all(|v| v.fields.iter().all(HirType::is_value_primitive)),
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
        HirType::U8 => "u8",
        HirType::U16 => "u16",
        HirType::U32 => "u32",
        HirType::U64 => "u64",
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

/// Owned name of a type id, for the synthesised box's own name.
fn type_name_of(ctx: &LowerCtx, id: TypeId) -> String {
    ctx.program.type_def(id).name().to_string()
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

/// One box for every `(trait, value)` pair the program's declarations imply,
/// minted once every crate has been lowered.
///
/// Codegen lowers a `TraitMethod` call in every body that writes one and reads
/// the trait's dispatch rows there, so a row has to exist for every pair the
/// declarations state — not only for those a reachable coercion happens to
/// build. This is the declaration half; it reads [`boxable_shape`], the
/// predicate the coercion path shares, so the two cannot disagree about what a
/// boxable pair is.
///
/// Idempotent: [`get_or_synth_box`] reuses a box a coercion site already
/// minted, so a program with call sites keeps exactly the boxes it had.
pub(crate) fn synth_declared_boxes(ctx: &mut LowerCtx) {
    // Snapshot the pairs first — `get_or_synth_box` appends to `program.types`
    // and `program.functions`, which a live iterator over either would not
    // survive. Ascending ids, so the boxes are minted in a deterministic order.
    let value_types: Vec<TypeId> = ctx
        .program
        .types
        .iter()
        .filter_map(|(id, def)| concrete_value_type(def).then_some(*id))
        .collect();
    for vid in value_types {
        for trait_id in ctx.program.value_type_trait_closure(vid) {
            // A name in `implements` that resolves to no trait is a program
            // already refused elsewhere; boxing it here would emit a shim for
            // a contract that does not exist.
            if !matches!(ctx.program.type_def(trait_id), HirTypeDef::Trait { .. }) {
                continue;
            }
            if let Some(boxable) = boxable_shape(ctx, trait_id, &HirType::User(vid)) {
                get_or_synth_box(ctx, trait_id, &boxable);
            }
        }
    }

    // A primitive reaches a trait through an `impl Self` body, which is the
    // only place a `(trait, primitive)` pair is recorded — no declaration
    // names it.
    let primitives: Vec<(TypeId, HirType)> = ctx
        .program
        .impl_self_methods
        .iter()
        .map(|m| (m.trait_id, m.receiver.clone()))
        .collect();
    for (trait_id, receiver) in primitives {
        if let Some(boxable) = boxable_shape(ctx, trait_id, &receiver) {
            get_or_synth_box(ctx, trait_id, &boxable);
        }
    }
}

/// `true` when a definition is a value type (struct / enum) a receiver can
/// have: concrete, so neither a template nor an instantiation whose
/// substitution still names a type parameter. Only such a type is boxed by
/// declaration — a template declares a layout no value carries, and an
/// abstract instantiation is not a type a value can be.
fn concrete_value_type(def: &HirTypeDef) -> bool {
    match def {
        // A template's fields still name its `type_params`; an instantiation
        // states the substitution in `type_args` and in its fields, so both
        // are asked.
        HirTypeDef::Struct {
            type_params,
            fields,
            type_args,
            ..
        } => {
            type_params.is_empty()
                && type_args.iter().all(|t| !t.contains_type_param())
                && fields.iter().all(|f| !f.ty.contains_type_param())
        }
        HirTypeDef::Enum { variants, .. } => variants
            .iter()
            .all(|v| v.fields.iter().all(|t| !t.contains_type_param())),
        HirTypeDef::Class { .. }
        | HirTypeDef::Exception { .. }
        | HirTypeDef::Trait { .. }
        | HirTypeDef::Alias { .. } => false,
    }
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
            assert!(ty.is_value_primitive(), "{ty:?} should be boxable");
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
            assert!(!ty.is_value_primitive(), "{ty:?} must not be boxable");
        }
    }

    /// Two widths boxed for one trait must not share a box-class name: the
    /// unbox shims are named after it, so a shared tag makes their symbols
    /// collide.
    #[test]
    fn test_prim_tag_names_every_boxable_primitive_apart() {
        let primitives = [
            HirType::I8,
            HirType::I16,
            HirType::I32,
            HirType::I64,
            HirType::U8,
            HirType::U16,
            HirType::U32,
            HirType::U64,
            HirType::F32,
            HirType::F64,
            HirType::Bool,
            HirType::Char,
        ];
        let tags: std::collections::HashSet<&str> = primitives.iter().map(prim_tag).collect();
        assert_eq!(tags.len(), primitives.len());
        assert!(!tags.contains("prim"));
    }

    #[test]
    fn test_prim_tag_is_identifier_safe_and_distinct() {
        assert_eq!(prim_tag(&HirType::I32), "i32");
        assert_eq!(prim_tag(&HirType::F64), "f64");
        assert_ne!(prim_tag(&HirType::I32), prim_tag(&HirType::I64));
    }
}

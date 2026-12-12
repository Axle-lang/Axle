//! Where a struct that holds a resource must be given a gesture, and where a
//! gesture has nothing to say.
//!
//! A struct read whole into a second place — a binding, a field, an element,
//! a return slot, an `own` parameter — would leave two values naming one
//! buffer. The line has to say which it means: `copy` or `own`. Whether a
//! struct holds a resource is a fact of its fields, which a body lowered
//! before the declaration cannot read, so each read is noted where it is
//! lowered and judged by [`settle_reads`] once the crate's declarations are.
//!
//! Only reads the author wrote pass through here. A body the compiler builds —
//! the element binding of a `for … of`, an instantiated generic — lowers no
//! AST at these sites and notes nothing.

use axle_diagnostics::Span;
use axle_hir_core::ids::{FunctionId, ParamId, TypeId};
use axle_hir_core::ty::{ArraySize, HirType};

use axle_ast::declaration::OwnershipKind;
use axle_hir::expr::{HirCallTarget, HirExpr, HirExprKind, PlaceRef};
use axle_hir::pretty;
use axle_hir::program::{HirProgram, HirTypeDef};

use super::functions::ValueGestureFns;
use super::lower::ValueGesture;
use crate::error::SemanticError;
use crate::hir_builder::ctx::LowerCtx;

/// A struct value read whole out of a place, into a second place.
pub(super) struct WholeRead {
    struct_id: TypeId,
    at: Span,
}

/// Note `value` when it reads a whole struct out of a place.
///
/// A value built where it stands (a literal, a call, a `copy`, an `own`) has
/// one name and is not noted.
///
/// A conditional yields one of its arms, so each arm is asked in its turn: a
/// place read behind `c ? a : b` is the same second name.
pub(crate) fn note_whole_read(ctx: &mut LowerCtx, value: &HirExpr) {
    let read = value.peel_casts();
    match &read.kind {
        HirExprKind::Ternary(choice) => {
            note_whole_read(ctx, &choice.then_expr);
            note_whole_read(ctx, &choice.else_expr);
            return;
        }
        HirExprKind::NullCoalesce(fallback) => {
            note_whole_read(ctx, &fallback.lhs);
            note_whole_read(ctx, &fallback.rhs);
            return;
        }
        HirExprKind::Match(choice) => {
            for arm in &choice.arms {
                note_whole_read(ctx, &arm.body);
            }
            return;
        }
        HirExprKind::Block(block) => {
            if let Some(result) = block.result.as_deref() {
                note_whole_read(ctx, result);
            }
            return;
        }
        _ => {}
    }
    if read.as_place().is_none() {
        return;
    }
    let HirType::User(struct_id) = &read.ty else {
        return;
    };
    if !ctx.program.is_struct_type(*struct_id) {
        return;
    }
    ctx.value_gestures.note(WholeRead {
        struct_id: *struct_id,
        at: value.span,
    });
}

/// `true` when `value` reads a whole binding: a local or a parameter.
pub(crate) fn names_a_binding(value: &HirExpr) -> bool {
    matches!(
        value.peel_casts().as_place(),
        Some(PlaceRef::Local(_) | PlaceRef::Param(_))
    )
}

/// Hold the arguments of a call to `callee` to what each parameter declares.
///
/// An `own` parameter keeps the value, so a struct read out of a place into it
/// is a whole read like any other. What the caller wrote in front of each
/// argument — nothing, `mut`, `own`, `copy` — is held to the right the
/// parameter claims, and nothing else ([`DeclaredParameter::judge`]).
///
/// `args` are the arguments of the callee's last parameters, so a receiver the
/// call site does not write is skipped from the front. A receiver the call
/// site does write is the call's subject, not an argument: it is never asked
/// for a marker.
pub(crate) fn check_arguments(ctx: &mut LowerCtx, callee: FunctionId, args: &[HirExpr]) {
    let Some(function) = ctx.program.functions.get(callee.0 as usize) else {
        return;
    };
    let unwritten = function.params.len().saturating_sub(args.len());
    let receiver = function.receiver_param();
    let callee_name = function.name.clone();
    let declared: Vec<DeclaredParameter> = function
        .params
        .iter()
        .skip(unwritten)
        .map(|param| DeclaredParameter {
            ownership: param.ownership,
            name: param.name.clone(),
            role: ParameterRole::of(receiver, param.id),
        })
        .collect();
    for (arg, parameter) in args.iter().zip(declared) {
        match parameter.ownership {
            OwnershipKind::Owned => note_whole_read(ctx, arg),
            OwnershipKind::Borrowed | OwnershipKind::Mutable => {}
        }
        match (parameter.role, parameter.ownership) {
            // A `mut self` method writes the value it is called on, which a
            // `let` keeps whole and a silent copy keeps apart from its place.
            (ParameterRole::Receiver, OwnershipKind::Mutable) => {
                ctx.refuse_write_into_a_held_value(arg, arg.span)
            }
            (ParameterRole::Receiver, OwnershipKind::Borrowed | OwnershipKind::Owned) => {}
            (ParameterRole::Written, _) => parameter.judge(ctx, arg, &callee_name),
        }
    }
}

/// What a callee declares about one parameter, taken out of the program so the
/// arguments can be judged while it is written to.
pub(super) struct DeclaredParameter {
    pub(super) ownership: OwnershipKind,
    pub(super) name: String,
    role: ParameterRole,
}

/// Whether a parameter is the call's subject or an argument the caller writes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ParameterRole {
    /// `self`: written before the dot, never in the argument list.
    Receiver,
    Written,
}

impl ParameterRole {
    /// The role of `param` in a callee whose receiver is `receiver`.
    fn of(receiver: Option<ParamId>, param: ParamId) -> Self {
        match receiver == Some(param) {
            true => ParameterRole::Receiver,
            false => ParameterRole::Written,
        }
    }
}

/// The gesture `arg` was written with, when it is one.
pub(super) fn gesture_of(gestures: &ValueGestureFns, arg: &HirExpr) -> Option<ValueGesture> {
    let HirExprKind::Call(call) = &arg.peel_casts().kind else {
        return None;
    };
    let HirCallTarget::Function(callee) = &call.target else {
        return None;
    };
    gestures.gesture_of(*callee)
}

/// Report every noted read whose struct holds a resource.
pub(super) fn settle_reads(ctx: &mut LowerCtx) {
    for read in ctx.value_gestures.take_reads() {
        if !holds_a_resource(&ctx.program, &HirType::User(read.struct_id)) {
            continue;
        }
        let name = pretty::pretty_type_id(&ctx.program.types, read.struct_id);
        ctx.err(SemanticError::struct_copy_unwritten(&name, read.at));
    }
}

/// Whether a value of type `ty` holds a resource a second name would share: a
/// dynamic array, an object, a `Shared<T>`, or a struct that holds one.
///
/// Numbers, `string`s, enums that own nothing and values laid out inline from
/// those are plain data, copied by the assignment. Anything this cannot see
/// through answers `true`: the cost is a gesture the author writes, where a
/// wrong `false` lets two values name one buffer with nothing said.
pub(crate) fn holds_a_resource(program: &HirProgram, ty: &HirType) -> bool {
    match ty {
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
        | HirType::Range(_)
        | HirType::Vec { .. }
        // A raw pointer is an address the author manages by hand.
        | HirType::Ptr(_) => false,
        HirType::Nullable(inner) => holds_a_resource(program, inner),
        HirType::Tuple(shape) => shape.elems.iter().any(|e| holds_a_resource(program, e)),
        HirType::Array { elem, size } => match size {
            ArraySize::Dynamic => true,
            ArraySize::Static(_) => holds_a_resource(program, elem),
        },
        HirType::User(id) => user_type_holds_a_resource(program, *id),
        HirType::HeapOwned(_)
        | HirType::HeapShared(_)
        | HirType::HeapWeak(_)
        | HirType::ArenaRef(..)
        | HirType::Borrow(_)
        | HirType::Function(_)
        | HirType::Future(_)
        | HirType::TraitObject { .. }
        | HirType::TypeParam(_)
        | HirType::Error => true,
    }
}

/// [`holds_a_resource`] for a user type: a struct is asked of its fields, an
/// enum that owns nothing is plain, and every reference type is a resource.
fn user_type_holds_a_resource(program: &HirProgram, id: TypeId) -> bool {
    if program.is_inert_value_type(id) {
        return false;
    }
    match program.resolved_def(id) {
        Some(HirTypeDef::Struct { fields, .. }) => fields
            .iter()
            .any(|field| holds_a_resource(program, &field.ty)),
        Some(
            HirTypeDef::Enum { .. }
            | HirTypeDef::Class { .. }
            | HirTypeDef::Exception { .. }
            | HirTypeDef::Trait { .. }
            | HirTypeDef::Alias { .. },
        )
        | None => true,
    }
}

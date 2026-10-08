//! The name a rejected async call points at, resolved from the site.
//!
//! Only the diagnostic's **subject**: the verdict is
//! [`SuspendingFrames`](axle_hir_facts::call::suspending::SuspendingFrames)'s,
//! and it may name a different body than the one that suspends when one site
//! reaches several — a trait slot naming one implementor that awaits.
//!
//! Entry: a call expression, or the `FunctionId` / `TypeId` a caller already
//! resolved. Exit: the name to print, or `None` when the target has none this
//! program can read — which the caller answers with the diagnostic worded for
//! an unnamed subject, rather than with a placeholder printed as if it were a
//! name.

use axle_hir::{FunctionId, HirCallExpr, HirCallTarget, HirProgram, HirTypeDef, TypeId};

/// The name of a function the caller resolved by id — the callee whose frame
/// holds a call the program cannot name.
pub(super) fn function_display_name(program: &HirProgram, id: FunctionId) -> Option<&str> {
    program.try_function(id).map(|f| f.name.as_str())
}

/// The name of the class whose constructor an allocation site runs.
pub(super) fn class_display_name(program: &HirProgram, class: TypeId) -> &str {
    program.type_def(class).name()
}

/// The name a call expression's rejection points at.
pub(super) fn callee_display_name<'a>(
    program: &'a HirProgram,
    call: &HirCallExpr,
) -> Option<&'a str> {
    match &call.target {
        HirCallTarget::Function(id) => function_display_name(program, *id),
        HirCallTarget::Method { class, method } => program
            .resolve_method(*class, *method)
            .map(|f| f.name.as_str()),
        HirCallTarget::Constructor(class) => Some(class_display_name(program, *class)),
        HirCallTarget::TraitMethod {
            trait_id,
            method_index,
        } => match program.type_def(*trait_id) {
            HirTypeDef::Trait { methods, .. } => {
                methods.get(*method_index as usize).map(|m| m.name.as_str())
            }
            HirTypeDef::Struct { .. }
            | HirTypeDef::Class { .. }
            | HirTypeDef::Exception { .. }
            | HirTypeDef::Enum { .. }
            | HirTypeDef::Alias { .. } => None,
        },
        // None carries a name this program can print; the refusal a value or
        // an import earns names no callee at all.
        HirCallTarget::Builtin(_)
        | HirCallTarget::VectorBuiltin { .. }
        | HirCallTarget::Indirect(_)
        | HirCallTarget::Import(_) => None,
    }
}

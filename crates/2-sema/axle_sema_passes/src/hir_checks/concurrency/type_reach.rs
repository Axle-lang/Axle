//! What a launch hands to the task, and what those values can hold.
//!
//! A `spawn` / `Thread::run` evaluates its operands (`HirSpawn::launch_args`)
//! on the spawner and packs them into the task's argument block, so every
//! value reachable from an operand crosses with it — through a pointer, an
//! element, a field of a class or struct, a base class, an enum payload or an
//! alias. Two of the things that may not cross are asked here: a function
//! value, whose captured environment belongs to the frame that built it
//! (E0734), and a `Future<T>` handle, a key into the minting task's own table
//! (E0729).
//!
//! Read-only over the program. A trait-typed value is not looked through:
//! its implementor is chosen at run time, and refusing every trait value
//! that crosses would refuse the implementors that hold neither.

use std::collections::HashSet;

use axle_hir_core::ids::TypeId;
use axle_hir_core::ty::HirType;

use axle_hir::program::{HirProgram, HirTypeDef};

/// The reachability questions a launch operand is asked, over one program.
pub(crate) struct TypeReach<'p> {
    program: &'p HirProgram,
}

impl<'p> TypeReach<'p> {
    /// Reachability queries over `program`.
    pub(crate) fn over(program: &'p HirProgram) -> Self {
        Self { program }
    }

    /// Whether a value of `ty` may hold a function value anywhere inside it.
    pub(crate) fn holds_function_value(&self, ty: &HirType) -> bool {
        self.reaches(ty, &|t| matches!(t, HirType::Function(_)))
    }

    /// Whether a value of `ty` may hold a `Future<T>` handle anywhere inside it.
    pub(crate) fn holds_future_handle(&self, ty: &HirType) -> bool {
        self.reaches(ty, &HirType::is_future_handle)
    }

    fn reaches(&self, ty: &HirType, leaf: &dyn Fn(&HirType) -> bool) -> bool {
        let mut seen = HashSet::new();
        reaches_from(self.program, ty, leaf, &mut seen)
    }
}

/// `seen` guards a recursive declaration (`class Node { next : Node }`): a
/// user type already entered answers through the visit in progress.
fn reaches_from(
    program: &HirProgram,
    ty: &HirType,
    leaf: &dyn Fn(&HirType) -> bool,
    seen: &mut HashSet<TypeId>,
) -> bool {
    if leaf(ty) {
        return true;
    }
    match ty {
        HirType::User(id) => reaches_user(program, *id, leaf, seen),
        // A trait-typed value is not looked through — the same reason the
        // module states: its implementor is chosen at run time. An application's
        // arguments name what the *contract* carries, not storage the value
        // holds.
        HirType::TraitObject { .. } => false,
        // A function value holds code and an environment, not the types its
        // signature names.
        HirType::Function(_) => false,
        // `contained_types` is exhaustive over `HirType`, so a new variant
        // that carries a type is added there and reached here.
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
        | HirType::ArenaRef(..)
        | HirType::HeapOwned(_)
        | HirType::HeapShared(_)
        | HirType::HeapWeak(_)
        | HirType::Borrow(_)
        | HirType::Ptr(_)
        | HirType::Array { .. }
        | HirType::Tuple(_)
        | HirType::Future(_)
        | HirType::Nullable(_)
        | HirType::Range(_)
        | HirType::Vec { .. }
        | HirType::TypeParam(_)
        | HirType::Error => ty
            .contained_types()
            .into_iter()
            .any(|inner| reaches_from(program, inner, leaf, seen)),
    }
}

fn reaches_user(
    program: &HirProgram,
    id: TypeId,
    leaf: &dyn Fn(&HirType) -> bool,
    seen: &mut HashSet<TypeId>,
) -> bool {
    if !seen.insert(id) {
        return false;
    }
    // A `.get`: a program reached through recovering analysis may carry an id
    // on a poisoned node that was never minted here.
    let Some((_, def)) = program.types.get(id.0 as usize) else {
        return false;
    };
    let in_own_parts = match def {
        HirTypeDef::Struct { .. } | HirTypeDef::Class { .. } | HirTypeDef::Exception { .. } => def
            .declared_fields()
            .iter()
            .any(|f| reaches_from(program, &f.ty, leaf, seen)),
        HirTypeDef::Enum { variants, .. } => variants
            .iter()
            .flat_map(|v| v.fields.iter())
            .any(|t| reaches_from(program, t, leaf, seen)),
        HirTypeDef::Alias { target, .. } => reaches_from(program, target, leaf, seen),
        HirTypeDef::Trait { .. } => false,
    };
    in_own_parts
        || def
            .base_class()
            .is_some_and(|base| reaches_user(program, base, leaf, seen))
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir_core::ty::{FnAbi, FunctionSig};

    use axle_hir::program::HirField;

    use super::*;

    fn class_with(fields: Vec<HirType>) -> HirTypeDef {
        HirTypeDef::Class {
            name: "Holder".into(),
            base: None,
            traits: Vec::new(),
            fields: fields
                .into_iter()
                .map(|ty| HirField {
                    name: "f".into(),
                    ty,
                    span: Span::new(0, 1),
                    visibility: Default::default(),
                })
                .collect(),
            methods: Vec::new(),
            type_params: Vec::new(),
            type_args: Vec::new(),
            template_id: None,
            facts: Default::default(),
            span: Span::new(0, 1),
        }
    }

    fn function_type() -> HirType {
        HirType::Function(FunctionSig {
            params: vec![],
            return_type: Box::new(HirType::I32),
            is_async: false,
            is_variadic: false,
            abi: FnAbi::Axle,
        })
    }

    #[test]
    fn test_holds_future_handle_through_a_shared_field_is_true() {
        let mut p = HirProgram::new();
        let holder = p.push_type(class_with(vec![HirType::Future(Box::new(HirType::I32))]));
        let shared = HirType::HeapShared(Box::new(HirType::User(holder)));
        assert!(TypeReach::over(&p).holds_future_handle(&shared));
        assert!(!TypeReach::over(&p).holds_function_value(&shared));
    }

    #[test]
    fn test_holds_function_value_through_a_class_field_is_true() {
        let mut p = HirProgram::new();
        let holder = p.push_type(class_with(vec![function_type()]));
        assert!(TypeReach::over(&p).holds_function_value(&HirType::User(holder)));
    }

    #[test]
    fn test_holds_nothing_in_a_scalar_class_is_false() {
        let mut p = HirProgram::new();
        let plain = p.push_type(class_with(vec![HirType::I32, HirType::String]));
        assert!(!TypeReach::over(&p).holds_function_value(&HirType::User(plain)));
        assert!(!TypeReach::over(&p).holds_future_handle(&HirType::User(plain)));
    }

    /// A function signature naming a `Future` is not a value holding one.
    #[test]
    fn test_holds_future_handle_ignores_a_function_signature() {
        let p = HirProgram::new();
        let sig = HirType::Function(FunctionSig {
            params: vec![HirType::Future(Box::new(HirType::I32))],
            return_type: Box::new(HirType::I32),
            is_async: false,
            is_variadic: false,
            abi: FnAbi::Axle,
        });
        assert!(!TypeReach::over(&p).holds_future_handle(&sig));
    }
}

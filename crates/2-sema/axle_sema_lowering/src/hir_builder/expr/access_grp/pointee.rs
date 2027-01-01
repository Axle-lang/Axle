//! What a `*` names, by the type of the value behind it.
//!
//! ```text
//!  let b = new Box();        *b   the object `b` already names
//!  let s = share new Box();  *s   the object the handle holds, lent
//!  let n : ptr<i32>          *n   the number stored at the address
//!  let a = new i32[4];       *&a  the array the name `a` holds
//! ```
//!
//! An object is only ever reached through its address, so the first two load
//! nothing: loading one would copy its bytes into a value no function takes.
//!
//! The type of a name tells a class (`Box*`) from its bytes (`Box`). An array and a
//! trait value have no such pair: the name of one is typed `i32[]` and already holds an
//! address. So `i32[]*` is the address of the *name*, and its `*` loads what it holds.
//!
//! Entry: the operand. Exit: a [`Pointee`], or `None` for a type a `*` cannot be written
//! on. Both sides of an assignment ask [`Pointee::behind`], which also refuses an
//! unchecked address outside `unsafe`.

use axle_diagnostics::Span;
use axle_hir_core::ty::HirType;

use axle_hir::expr::HirExpr;
use axle_hir::program::HirProgram;

use crate::error::SemanticError;
use crate::hir_builder::ctx::LowerCtx;

/// What `*x` names.
#[derive(Debug, Clone, PartialEq)]
pub(super) enum Pointee {
    /// `x` is an object: `*x` is that object, under the same ownership.
    Itself,
    /// `x` is a `Shared<T>` handle: `*x` is the object or the array it holds.
    Lent,
    /// `x` is the address of a value of this type.
    Stored(HirType),
}

impl Pointee {
    /// What the `*` of `span` names behind `pointer`. `operation` says what it does there,
    /// for the refusal of an unchecked address.
    pub(super) fn behind(
        ctx: &mut LowerCtx,
        pointer: &HirExpr,
        operation: &str,
        span: Span,
    ) -> Option<Self> {
        let pointee = Self::of(&ctx.program, &pointer.ty)?;
        let is_unchecked = pointee.is_an_unchecked_address(&ctx.program, &pointer.ty);
        if is_unchecked && !ctx.in_unsafe() {
            ctx.err(SemanticError::raw_ptr_op_outside_unsafe(operation, span));
        }
        Some(pointee)
    }

    fn of(program: &HirProgram, operand: &HirType) -> Option<Self> {
        // The object of a `Weak<T>` may be gone: only `upgrade` tells.
        if matches!(operand, HirType::HeapWeak(_)) {
            return None;
        }
        let behind = operand.peel_pointer()?;
        let is_an_object = Self::is_an_object(program, behind);
        let is_lendable = is_an_object || Self::is_held_by_its_name(program, behind);
        if operand.is_strong_refcounted() && is_lendable {
            return Some(Self::Lent);
        }
        // A raw pointer is an address to read at, whatever it leads to.
        let is_raw = matches!(operand, HirType::Ptr(_));
        if is_an_object && !is_raw {
            return Some(Self::Itself);
        }
        Some(Self::Stored(behind.clone()))
    }

    /// Whether `*` loads from an address nobody checks: a `ptr<T>`, or what `&x` gives.
    ///
    /// The address of a struct is typed `Point*`, as the value of `new Point()` is, so the
    /// type cannot tell them apart and the `*` is allowed. The `&` was refused before it.
    fn is_an_unchecked_address(&self, program: &HirProgram, operand: &HirType) -> bool {
        match self {
            Self::Itself | Self::Lent => false,
            Self::Stored(value) => match operand {
                HirType::Ptr(_) => true,
                HirType::HeapShared(_) => false,
                _ => !matches!(value, HirType::User(id) if program.is_value_type(*id)),
            },
        }
    }

    /// The bytes of a class, which a name reaches through `Box*`.
    fn is_an_object(program: &HirProgram, ty: &HirType) -> bool {
        matches!(ty, HirType::User(id) if !program.is_value_type(*id) && !program.is_trait(*id))
    }

    /// An array or a trait value: its name holds an address under this very type. A trait
    /// a signature names is still a `User` here.
    fn is_held_by_its_name(program: &HirProgram, ty: &HirType) -> bool {
        if let HirType::User(id) = ty {
            return program.is_trait(*id);
        }
        ty.is_dynamic_array() || matches!(ty, HirType::TraitObject { .. })
    }
}

#[cfg(test)]
mod tests {
    use axle_hir_core::ids::TypeId;
    use axle_hir_core::ty::ArraySize;

    use axle_hir::program::HirTypeDef;

    use super::*;

    fn a_class(program: &mut HirProgram) -> HirType {
        let id = program.push_type(HirTypeDef::Class {
            name: "Box".into(),
            base: None,
            traits: vec![],
            fields: vec![],
            methods: vec![],
            type_params: vec![],
            type_args: vec![],
            template_id: None,
            span: Span::dummy(),
            facts: Default::default(),
        });
        HirType::User(id)
    }

    fn value_struct(program: &mut HirProgram) -> HirType {
        let id = program.push_type(HirTypeDef::Struct {
            name: "Point".to_string(),
            fields: Vec::new(),
            traits: Vec::new(),
            methods: Vec::new(),
            type_params: Vec::new(),
            type_args: Vec::new(),
            template_id: None,
            span: Span::new(0, 1),
        });
        HirType::User(id)
    }

    fn a_trait() -> HirType {
        HirType::TraitObject {
            trait_id: TypeId::new(900),
            args: Vec::new(),
        }
    }

    /// A trait as a signature names it.
    fn a_named_trait(program: &mut HirProgram) -> HirType {
        let id = program.push_type(HirTypeDef::Trait {
            name: "Named".into(),
            span: Span::dummy(),
            extends: Vec::new(),
            methods: Vec::new(),
            type_params: Vec::new(),
        });
        HirType::User(id)
    }

    fn numbers() -> HirType {
        HirType::Array {
            elem: Box::new(HirType::I32),
            size: ArraySize::Dynamic,
        }
    }

    fn owned(ty: HirType) -> HirType {
        HirType::HeapOwned(Box::new(ty))
    }

    fn shared(ty: HirType) -> HirType {
        HirType::HeapShared(Box::new(ty))
    }

    #[test]
    fn test_pointee_of_a_shared_object_or_array_is_lent() {
        let mut program = HirProgram::new();
        let object = a_class(&mut program);
        let named = a_named_trait(&mut program);
        for held in [object, named, a_trait(), numbers()] {
            assert_eq!(Pointee::of(&program, &shared(held)), Some(Pointee::Lent));
        }
    }

    #[test]
    fn test_pointee_of_an_object_is_the_object_itself() {
        let mut program = HirProgram::new();
        let object = a_class(&mut program);
        assert_eq!(Pointee::of(&program, &owned(object)), Some(Pointee::Itself));
    }

    /// `*&name`: the name of an array, of a trait value or of an object holds an
    /// address, and `&` leads to the name. Taking that for the thing it names hands
    /// out the address of a variable.
    #[test]
    fn test_pointee_of_the_address_of_a_name_is_what_the_name_holds() {
        let mut program = HirProgram::new();
        let object = owned(a_class(&mut program));
        let named = a_named_trait(&mut program);
        for held in [numbers(), named, a_trait(), object, shared(numbers())] {
            let stored = Some(Pointee::Stored(held.clone()));
            assert_eq!(Pointee::of(&program, &owned(held)), stored);
        }
    }

    #[test]
    fn test_pointee_of_a_value_is_what_is_stored_there() {
        let mut program = HirProgram::new();
        let point = value_struct(&mut program);
        for value in [HirType::I32, HirType::String, point] {
            let stored = Some(Pointee::Stored(value.clone()));
            assert_eq!(Pointee::of(&program, &owned(value.clone())), stored);
            assert_eq!(Pointee::of(&program, &shared(value)), stored);
        }
    }

    #[test]
    fn test_pointee_of_a_raw_pointer_is_always_stored() {
        let mut program = HirProgram::new();
        let object = a_class(&mut program);
        for held in [numbers(), object] {
            let raw = HirType::Ptr(Some(Box::new(held.clone())));
            assert_eq!(Pointee::of(&program, &raw), Some(Pointee::Stored(held)));
        }
    }

    fn is_unchecked(program: &HirProgram, operand: &HirType) -> bool {
        let pointee = Pointee::of(program, operand).expect("a pointer names something");
        pointee.is_an_unchecked_address(program, operand)
    }

    #[test]
    fn test_pointee_the_address_of_a_name_and_a_raw_pointer_are_unchecked() {
        let mut program = HirProgram::new();
        let object = owned(a_class(&mut program));
        for held in [HirType::I32, HirType::String, numbers(), object] {
            assert!(is_unchecked(&program, &owned(held.clone())));
            assert!(is_unchecked(&program, &HirType::Ptr(Some(Box::new(held)))));
        }
    }

    #[test]
    fn test_pointee_an_object_a_handle_and_a_new_struct_are_checked() {
        let mut program = HirProgram::new();
        let object = a_class(&mut program);
        let point = value_struct(&mut program);
        assert!(!is_unchecked(&program, &owned(object.clone())));
        assert!(!is_unchecked(&program, &owned(point)));
        for held in [object, numbers(), HirType::I32] {
            assert!(!is_unchecked(&program, &shared(held)));
        }
    }

    #[test]
    fn test_pointee_a_raw_pointer_to_a_struct_is_unchecked() {
        let mut program = HirProgram::new();
        let point = value_struct(&mut program);
        assert!(is_unchecked(&program, &HirType::Ptr(Some(Box::new(point)))));
    }

    #[test]
    fn test_pointee_of_a_weak_handle_or_a_number_is_none() {
        let program = HirProgram::new();
        let weak = HirType::HeapWeak(Box::new(a_trait()));
        assert_eq!(Pointee::of(&program, &weak), None);
        assert_eq!(Pointee::of(&program, &HirType::I32), None);
    }
}

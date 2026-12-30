//! What duplicating a value of a given type takes.
//!
//! Entry: a resolved type and the program whose definitions it names. Exit: a
//! [`CopyShape`], total over [`HirType`] — every type gets a way to be copied or
//! the refusal that it has none. A refusal is the answer for whatever this
//! module cannot prove independent after the copy: a wrong `Bitwise` would give
//! two values one buffer, which is the sharing `copy` exists to end.

use axle_hir_core::ids::TypeId;
use axle_hir_core::ty::{ArraySize, HirType};

use axle_hir::program::{HirProgram, HirTypeDef};

/// The method a class declares to say how one of its objects is duplicated.
pub(super) const CLONE_METHOD: &str = "clone";

/// How one value is duplicated.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum CopyShape {
    /// The bytes are the value: a number, an enum without a payload, a struct
    /// of plain data — or a `Shared<T>`, whose copy is a second counted holder.
    Bitwise,
    /// A `string`: the copy gets a buffer of its own.
    DetachedString,
    /// A dynamic array of numbers, of `Shared<T>` or of `string`: the copy
    /// gets a buffer of its own, filled from the source.
    FlatArray,
    /// An object whose class declares how it is duplicated: the copy is what
    /// its `clone()` answers.
    ClonedObject(TypeId),
    /// A dynamic array of structs holding storage, or of objects with a
    /// `clone()`: a buffer of its own, each element duplicated in its turn.
    ElementwiseArray,
    /// A `T | null` whose payload sits behind a pointer: null stays null,
    /// anything else is duplicated as its payload.
    UnderNullTest,
    /// A struct holding something that is not `Bitwise`: copied field by field.
    FieldByField(TypeId),
    /// Nothing duplicates it.
    Refused,
}

impl CopyShape {
    /// The shape a value of type `ty` is copied in.
    pub(super) fn of(program: &HirProgram, ty: &HirType) -> CopyShape {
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
            | HirType::Range(_)
            | HirType::Vec { .. } => CopyShape::Bitwise,
            // The refcount pass counts a `Shared<T>` stored into a struct
            // literal, so the copy co-owns the object.
            HirType::HeapShared(_) => CopyShape::Bitwise,
            HirType::String => CopyShape::DetachedString,
            HirType::Nullable(inner) => CopyShape::of_nullable(program, inner),
            HirType::Tuple(shape) => CopyShape::of_inline(program, shape.elems.iter()),
            HirType::Array { elem, size } => match size {
                ArraySize::Dynamic => CopyShape::of_dynamic_array(program, elem),
                ArraySize::Static(_) => CopyShape::of_inline(program, [elem.as_ref()].into_iter()),
            },
            HirType::HeapOwned(inner) if inner.is_dynamic_array() => CopyShape::of(program, inner),
            HirType::HeapOwned(inner) => match inner.as_ref() {
                HirType::User(class) => CopyShape::of_object(program, *class, ty),
                _ => CopyShape::Refused,
            },
            HirType::User(id) => CopyShape::of_user(program, *id),
            // A weak edge, an arena or borrowed reference, a raw pointer, a
            // function value and its environment, a task handle, a trait
            // object: each names storage with an identity or an owner the copy
            // cannot reproduce.
            HirType::HeapWeak(_)
            | HirType::ArenaRef(..)
            | HirType::Borrow(_)
            | HirType::Ptr(_)
            | HirType::Function(_)
            | HirType::Future(_)
            | HirType::TraitObject { .. }
            | HirType::TypeParam(_)
            | HirType::Error => CopyShape::Refused,
        }
    }

    /// `true` when the copy is the value's own bytes.
    fn is_bitwise(self) -> bool {
        self == CopyShape::Bitwise
    }

    /// A `T | null`: its bytes when the payload's are, and a duplicate under a
    /// null test when the payload sits behind a pointer — a string, an array,
    /// an object. A struct payload is refused: its nullable form is a tagged
    /// value whose teardown nothing runs.
    fn of_nullable(program: &HirProgram, payload: &HirType) -> CopyShape {
        match CopyShape::of(program, payload) {
            CopyShape::Bitwise => CopyShape::Bitwise,
            CopyShape::DetachedString
            | CopyShape::FlatArray
            | CopyShape::ElementwiseArray
            | CopyShape::ClonedObject(_) => CopyShape::UnderNullTest,
            CopyShape::FieldByField(_) | CopyShape::UnderNullTest | CopyShape::Refused => {
                CopyShape::Refused
            }
        }
    }

    /// A value laid out inline from `parts` (a tuple, a fixed-size array): its
    /// bytes are the value only when every part's are.
    fn of_inline<'a>(
        program: &HirProgram,
        mut parts: impl Iterator<Item = &'a HirType>,
    ) -> CopyShape {
        if parts.all(|part| CopyShape::of(program, part).is_bitwise()) {
            CopyShape::Bitwise
        } else {
            CopyShape::Refused
        }
    }

    /// A `T[]`: a fresh buffer when each slot is a number, a `Shared<T>` or a
    /// `string`, the element kinds the array concatenation copies with every
    /// slot accounted for. A `string[]` names its strings without owning them,
    /// and so does its copy: the buffer is the copy's own, the strings are
    /// whoever's they were.
    ///
    /// An element that needs a duplicate of its own — a struct holding
    /// storage, an object its class can clone — makes the array a walk.
    fn of_dynamic_array(program: &HirProgram, elem: &HirType) -> CopyShape {
        let flat =
            elem.is_value_primitive() || matches!(elem, HirType::HeapShared(_) | HirType::String);
        if flat {
            return CopyShape::FlatArray;
        }
        match CopyShape::of(program, elem) {
            CopyShape::FieldByField(_) | CopyShape::ClonedObject(_) => CopyShape::ElementwiseArray,
            CopyShape::Bitwise
            | CopyShape::DetachedString
            | CopyShape::FlatArray
            | CopyShape::ElementwiseArray
            | CopyShape::UnderNullTest
            | CopyShape::Refused => CopyShape::Refused,
        }
    }

    /// An object held as `held`: duplicated by the `clone()` its class
    /// declares, when that method takes nothing but its receiver and answers
    /// an object of that class. A class that declares none has no copy — one
    /// made field by field would skip whatever its constructor establishes.
    fn of_object(program: &HirProgram, class: TypeId, held: &HirType) -> CopyShape {
        if !matches!(program.resolved_def(class), Some(HirTypeDef::Class { .. })) {
            return CopyShape::Refused;
        }
        let Some(clone) = program.resolve_class_method_fid(class, CLONE_METHOD) else {
            return CopyShape::Refused;
        };
        let clone = program.function(clone);
        let takes_only_its_receiver = clone.params.len() == 1 && !clone.kind.is_static_method();
        // A field spells the object `HeapOwned<User>` and an array slot spells
        // it bare; the method answers one of the two, and either is the object.
        let answers_the_object = |ty: &HirType| match ty {
            HirType::User(id) => *id == class,
            HirType::HeapOwned(inner) => {
                matches!(inner.as_ref(), HirType::User(id) if *id == class)
            }
            _ => false,
        };
        if takes_only_its_receiver
            && answers_the_object(&clone.return_type)
            && answers_the_object(held)
        {
            CopyShape::ClonedObject(class)
        } else {
            CopyShape::Refused
        }
    }

    /// A user type: a struct is copied field by field unless it is plain data
    /// throughout, an enum only when no variant carries a resource, a class by
    /// its `clone()`, and an exception or a trait never.
    fn of_user(program: &HirProgram, id: TypeId) -> CopyShape {
        if program.is_inert_value_type(id) {
            return CopyShape::Bitwise;
        }
        match program.resolved_def(id) {
            Some(HirTypeDef::Struct { .. }) => CopyShape::FieldByField(id),
            Some(HirTypeDef::Class { .. }) => CopyShape::of_object(program, id, &HirType::User(id)),
            Some(
                HirTypeDef::Enum { .. }
                | HirTypeDef::Exception { .. }
                | HirTypeDef::Trait { .. }
                | HirTypeDef::Alias { .. },
            )
            | None => CopyShape::Refused,
        }
    }
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir_core::naming::Visibility;

    use axle_hir::program::HirField;

    use super::*;

    const SHARED_PAYLOAD: TypeId = TypeId::new(900);

    fn field(name: &str, ty: HirType) -> HirField {
        HirField {
            name: name.to_string(),
            ty,
            span: Span::new(0, 1),
            visibility: Visibility::Public,
        }
    }

    fn struct_of(program: &mut HirProgram, name: &str, fields: Vec<HirField>) -> TypeId {
        program.push_type(HirTypeDef::Struct {
            name: name.to_string(),
            fields,
            traits: Vec::new(),
            methods: Vec::new(),
            type_params: Vec::new(),
            type_args: Vec::new(),
            template_id: None,
            span: Span::new(0, 1),
        })
    }

    fn dynamic(elem: HirType) -> HirType {
        HirType::Array {
            elem: Box::new(elem),
            size: ArraySize::Dynamic,
        }
    }

    #[test]
    fn test_copy_shape_of_a_number_is_its_bytes() {
        let program = HirProgram::new();
        assert_eq!(CopyShape::of(&program, &HirType::I32), CopyShape::Bitwise);
    }

    #[test]
    fn test_copy_shape_of_a_string_is_a_detached_buffer() {
        let program = HirProgram::new();
        assert_eq!(
            CopyShape::of(&program, &HirType::String),
            CopyShape::DetachedString
        );
    }

    #[test]
    fn test_copy_shape_of_a_number_array_is_a_fresh_buffer() {
        let program = HirProgram::new();
        assert_eq!(
            CopyShape::of(&program, &dynamic(HirType::I64)),
            CopyShape::FlatArray
        );
    }

    #[test]
    fn test_copy_shape_of_a_string_array_is_a_fresh_buffer() {
        let program = HirProgram::new();
        assert_eq!(
            CopyShape::of(&program, &dynamic(HirType::String)),
            CopyShape::FlatArray
        );
    }

    #[test]
    fn test_copy_shape_of_a_shared_handle_is_a_second_holder() {
        let program = HirProgram::new();
        let shared = HirType::HeapShared(Box::new(HirType::User(SHARED_PAYLOAD)));
        assert_eq!(CopyShape::of(&program, &shared), CopyShape::Bitwise);
    }

    #[test]
    fn test_copy_shape_of_a_struct_holding_a_buffer_goes_field_by_field() {
        let mut program = HirProgram::new();
        let buf = struct_of(
            &mut program,
            "Buf",
            vec![field("data", dynamic(HirType::I32))],
        );
        assert_eq!(
            CopyShape::of(&program, &HirType::User(buf)),
            CopyShape::FieldByField(buf)
        );
    }

    #[test]
    fn test_copy_shape_of_a_struct_of_numbers_is_its_bytes() {
        let mut program = HirProgram::new();
        let point = struct_of(&mut program, "Point", vec![field("x", HirType::I32)]);
        assert_eq!(
            CopyShape::of(&program, &HirType::User(point)),
            CopyShape::Bitwise
        );
    }

    #[test]
    fn test_copy_shape_of_an_object_is_refused() {
        let program = HirProgram::new();
        let object = HirType::HeapOwned(Box::new(HirType::User(SHARED_PAYLOAD)));
        assert_eq!(CopyShape::of(&program, &object), CopyShape::Refused);
    }

    #[test]
    fn test_copy_shape_of_a_nullable_buffer_is_copied_under_a_null_test() {
        let program = HirProgram::new();
        let nullable = HirType::Nullable(Box::new(dynamic(HirType::I32)));
        assert_eq!(CopyShape::of(&program, &nullable), CopyShape::UnderNullTest);
    }

    #[test]
    fn test_copy_shape_of_an_array_of_structs_holding_a_buffer_is_a_walk() {
        let mut program = HirProgram::new();
        let buf = struct_of(
            &mut program,
            "Buf",
            vec![field("data", dynamic(HirType::I32))],
        );
        assert_eq!(
            CopyShape::of(&program, &dynamic(HirType::User(buf))),
            CopyShape::ElementwiseArray
        );
    }

    #[test]
    fn test_copy_shape_of_an_array_of_arrays_is_refused() {
        let program = HirProgram::new();
        let nested = dynamic(dynamic(HirType::I32));
        assert_eq!(CopyShape::of(&program, &nested), CopyShape::Refused);
    }
}

//! The types a value holds instances of, one level down.
//!
//! Entry: any [`HirType`]. Exit: its direct parts, in declaration order; a walk that
//! needs them all recurses. A type the program declares answers for its name alone, its
//! fields being the program's to list.

use std::slice;

use crate::ty::HirType;

impl HirType {
    /// The types this one wraps, is made of, or was given: the object of a handle, the
    /// element of an array, the parts of a tuple, the result of a task, the arguments of
    /// a trait.
    ///
    /// A function type holds no instance of its signature, and what a closure captured
    /// lives in its environment. A range, a raw pointer and a vector own none either.
    pub fn held_types(&self) -> &[HirType] {
        match self {
            HirType::HeapOwned(inner)
            | HirType::HeapShared(inner)
            | HirType::HeapWeak(inner)
            | HirType::Borrow(inner)
            | HirType::Nullable(inner)
            | HirType::Future(inner)
            | HirType::ArenaRef(inner, _)
            | HirType::Array { elem: inner, .. } => slice::from_ref(inner.as_ref()),
            HirType::Tuple(shape) => shape,
            HirType::TraitObject { args, .. } => args,
            HirType::User(_)
            | HirType::Function(_)
            | HirType::Range(_)
            | HirType::Ptr(_)
            | HirType::Vec { .. }
            | HirType::Bounded { .. }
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
            | HirType::Error
            | HirType::String
            | HirType::TypeParam(_) => &[],
        }
    }

    /// Whether this type is a function value or holds one, a declared type answering for
    /// its name alone.
    pub fn holds_function_value(&self) -> bool {
        let is_one = matches!(self, HirType::Function(_));
        is_one || self.held_types().iter().any(HirType::holds_function_value)
    }
}

#[cfg(test)]
mod tests {
    use crate::ids::TypeId;
    use crate::ty::{ArraySize, FnAbi, FunctionSig, TupleShape};

    use super::*;

    const NODE: HirType = HirType::User(TypeId::new(1));

    #[test]
    fn test_held_types_wrapper_holds_what_it_wraps() {
        let wrappers = [
            HirType::HeapShared(Box::new(NODE)),
            HirType::Nullable(Box::new(NODE)),
            HirType::Future(Box::new(NODE)),
            HirType::Array {
                elem: Box::new(NODE),
                size: ArraySize::Dynamic,
            },
        ];
        for wrapper in wrappers {
            assert_eq!(wrapper.held_types(), [NODE], "{wrapper:?}");
        }
    }

    #[test]
    fn test_held_types_tuple_and_trait_list_every_part() {
        let pair = HirType::Tuple(TupleShape::unlabelled(vec![NODE, HirType::I32]));
        let reader = HirType::TraitObject {
            trait_id: TypeId::new(2),
            args: vec![HirType::I32, NODE],
        };
        assert_eq!(pair.held_types(), [NODE, HirType::I32]);
        assert_eq!(reader.held_types(), [HirType::I32, NODE]);
    }

    #[test]
    fn test_holds_function_value_sees_through_every_wrapper() {
        let function = HirType::Function(FunctionSig {
            params: vec![NODE],
            return_type: Box::new(HirType::I32),
            is_variadic: false,
            abi: FnAbi::default(),
        });
        let pair = TupleShape::unlabelled(vec![HirType::I32, function.clone()]);
        let holders = [
            function.clone(),
            HirType::Nullable(Box::new(function.clone())),
            HirType::Tuple(pair),
            HirType::Array {
                elem: Box::new(function),
                size: ArraySize::Static(2),
            },
        ];
        for holder in holders {
            assert!(holder.holds_function_value(), "{holder:?}");
        }
        for other in [NODE, HirType::I32, HirType::String] {
            assert!(!other.holds_function_value(), "{other:?}");
        }
    }

    /// A raw pointer names an instance somebody else holds.
    #[test]
    fn test_held_types_pointer_number_and_name_hold_nothing() {
        for ty in [HirType::Ptr(Some(Box::new(NODE))), HirType::I64, NODE] {
            assert!(ty.held_types().is_empty(), "{ty:?}");
        }
    }
}

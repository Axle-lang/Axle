//! Which values a `mut` or an `own` parameter has a right over.
//!
//! A parameter's ownership and the caller's grant (`mut x`, `own x`) name a
//! right over the value passed. Whether a type has anything that right is a
//! right over is a property of its definition, asked by the declaration
//! (E0797) and by the call site (E0798, E0795) alike, so it is answered once,
//! here.

use axle_hir_core::ty::{ArraySize, HirType};

use crate::program::{HirProgram, HirTypeDef};

impl HirProgram {
    /// Whether a callee granted `mut` over a value of `ty` has something to
    /// write: anything but a number, a `bool`, a `char`, a `string` or an enum,
    /// each of which a callee can only replace in its own copy.
    pub fn has_something_to_write(&self, ty: &HirType) -> bool {
        let enum_value = matches!(ty, HirType::User(id) if self.is_enum_type(*id));
        !(ty.is_value_primitive() || ty.is_string() || enum_value)
    }

    /// Whether a value of `ty` is handed over by a handle `own` names: an
    /// object, a `T[]`, a `Trait`, or a nullable, tuple or `T[N]` holding
    /// one.
    ///
    /// A struct is not one of them: its `own` is a gesture with a transfer of
    /// its own, and a plain-data struct is copied by the call. Nor is a
    /// `Shared<T>` or a `Weak<T>`: an `own` parameter takes one more reference
    /// and the caller keeps its own, so the caller gives nothing away.
    pub fn hands_over_by_handle(&self, ty: &HirType) -> bool {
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
            | HirType::Ptr(_)
            | HirType::ArenaRef(..)
            | HirType::Borrow(_)
            | HirType::Function(_)
            | HirType::Future(_)
            | HirType::TypeParam(_)
            | HirType::Error
            | HirType::HeapShared(_)
            | HirType::HeapWeak(_) => false,
            HirType::Nullable(inner) => self.hands_over_by_handle(inner),
            HirType::Tuple(shape) => shape
                .elems
                .iter()
                .any(|elem| self.hands_over_by_handle(elem)),
            HirType::Array { elem, size } => match size {
                ArraySize::Dynamic => true,
                ArraySize::Static(_) => self.hands_over_by_handle(elem),
            },
            HirType::HeapOwned(_) | HirType::TraitObject { .. } => true,
            HirType::User(id) => match self.is_inert_value_type(*id) {
                true => false,
                false => matches!(
                    self.resolved_def(*id),
                    Some(
                        HirTypeDef::Class { .. }
                            | HirTypeDef::Exception { .. }
                            | HirTypeDef::Trait { .. }
                    )
                ),
            },
        }
    }
}

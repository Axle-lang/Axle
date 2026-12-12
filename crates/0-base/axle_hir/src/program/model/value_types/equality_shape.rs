//! Which types `===` and `==` can be asked of.
//!
//! `===` asks of each operand whether it has an identity; `==` asks whether the
//! type carries an equality only a declared `equals` can supply. Both answers
//! live in the type *definition*, so they sit on the program beside the other
//! value-type queries.

use axle_hir_core::ids::TypeId;
use axle_hir_core::ty::{ArraySize, HirType};

use crate::program::{HirProgram, HirTypeDef};

impl HirProgram {
    /// Whether two values of `ty` can be the **same object**: a class, an
    /// exception, a trait object, a `T[]`, a `Shared<T>` / `Weak<T>`, an owning
    /// or borrowed handle, or a `T | null` over one.
    ///
    /// The question `===` asks of each operand. A number, a `bool`, a `char`, a
    /// `string`, an enum, a struct, a tuple, a `T[N]` or a function value is a
    /// value: a second binding of it is a second value, so "the same one" has no
    /// meaning and `==` is the operator. The bare `null` literal (`Unit` under a
    /// nullable) and an already-errored operand answer `true`: refusing them
    /// would file a second diagnostic on a mistake already reported.
    pub fn has_identity(&self, ty: &HirType) -> bool {
        match ty {
            HirType::ArenaRef(..)
            | HirType::HeapOwned(_)
            | HirType::HeapShared(_)
            | HirType::HeapWeak(_)
            | HirType::Ptr(_)
            | HirType::TraitObject { .. }
            | HirType::Array {
                size: ArraySize::Dynamic,
                ..
            }
            | HirType::Unit
            | HirType::TypeParam(_)
            | HirType::Error => true,
            HirType::Borrow(inner) | HirType::Nullable(inner) => self.has_identity(inner),
            HirType::User(id) => !self.is_value_type(*id),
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
            | HirType::String
            | HirType::Array {
                size: ArraySize::Static(_),
                ..
            }
            | HirType::Tuple(_)
            | HirType::Function(_)
            | HirType::Future(_)
            | HirType::Range(_)
            | HirType::Vec { .. } => false,
        }
    }

    /// Whether `==` on `ty` means something only a declared `equals` can say: a
    /// `struct`, an `enum` with a payload, or a class / exception (bare or
    /// owned).
    ///
    /// A payload-free enum is its tag and a number is its value, so neither
    /// asks. Anything that does ask and has no `equals` is refused rather than
    /// compared by tag or by address, since both silently answer a different
    /// question.
    pub fn needs_declared_equality(&self, ty: &HirType) -> bool {
        let Some(id) = self.equality_owner(ty) else {
            return false;
        };
        match self.types.get(id.0 as usize).map(|(_, def)| def) {
            Some(HirTypeDef::Struct { .. })
            | Some(HirTypeDef::Class { .. })
            | Some(HirTypeDef::Exception { .. }) => true,
            Some(HirTypeDef::Enum { variants, .. }) => {
                variants.iter().any(|variant| !variant.fields.is_empty())
            }
            Some(HirTypeDef::Trait { .. }) | Some(HirTypeDef::Alias { .. }) | None => false,
        }
    }

    /// The user type a `==` operand of `ty` names: the type itself, or the class
    /// an owning handle points at. Every other shape names none, so it is the
    /// type whose `equals` a comparison of `ty` calls.
    #[allow(clippy::wildcard_enum_match_arm)]
    pub fn equality_owner(&self, ty: &HirType) -> Option<TypeId> {
        match ty {
            HirType::User(id) => Some(*id),
            HirType::HeapOwned(inner) => match inner.as_ref() {
                HirType::User(id) if !self.is_value_type(*id) => Some(*id),
                _ => None,
            },
            _ => None,
        }
    }
}

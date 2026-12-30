//! What a value whose bytes are all zero is missing: the places where its type
//! promises a pointer and zero is null.
//!
//! An object is allocated zeroed when its constructor does not write every
//! field. A number starts at `0` and a `T | null` starts null, as their types
//! say. A `string`, an object or a function value has no such reading: the
//! first use goes through a null pointer.
//!
//! Entry: a type of a built program. Exit: one [`FieldPath`] per missing
//! pointer, in declaration order; none when zero is a value of the type.
//!
//! Which way it errs: a `T[N]` is not reported, and neither is a stdlib handle.
//! A fixed buffer starts with null slots as `new T[n]` does, and a zero handle
//! names no resource, which the call that receives it refuses.

use axle_hir_core::ids::TypeId;
use axle_hir_core::positions::FieldIndex;
use axle_hir_core::ty::{ArraySize, HirType};

use crate::expr::{HirExprKind, HirLValue, PlaceStep};
use crate::program::{HirProgram, HirTypeDef};

/// The field indices leading from a value to one place inside it, outermost
/// first. Empty for the value itself.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FieldPath {
    /// One declared index per struct entered.
    pub steps: Vec<FieldIndex>,
}

impl FieldPath {
    /// The field of `self` a store to `target` writes, `None` for a target that is
    /// no field of `self`, or is reached through an element, a tuple or a pointer.
    ///
    /// Each step is a position in the flattened layout of the object `self` is,
    /// whichever base placed the slot.
    pub fn written_in_self(target: &HirLValue) -> Option<Self> {
        let HirLValue::Field {
            receiver, index, ..
        } = target
        else {
            return None;
        };
        let mut path = Self {
            steps: vec![*index],
        };
        let mut steps = receiver.place_steps();
        for step in steps.by_ref() {
            let PlaceStep::Field(field) = step else {
                return None;
            };
            path = path.inside_field(field.index);
        }
        matches!(steps.reached().kind, HirExprKind::SelfExpr).then_some(path)
    }

    /// `self`, read out of field `index` of an enclosing value.
    pub fn inside_field(mut self, index: FieldIndex) -> Self {
        self.steps.insert(0, index);
        self
    }

    /// `true` when a store to `self` also writes the place `inner` names.
    pub fn covers(&self, inner: &FieldPath) -> bool {
        inner.steps.starts_with(&self.steps)
    }
}

impl HirProgram {
    /// The places of a zeroed value of type `ty` that hold a null pointer their
    /// own type denies.
    ///
    /// A struct is entered, since each of its fields can be stored on its own. A
    /// tuple or an enum is written whole, so a pointer missing inside one is
    /// reported as the value itself.
    pub fn null_places_when_zeroed(&self, ty: &HirType) -> Vec<FieldPath> {
        ZeroedValue {
            program: self,
            entered: Vec::new(),
        }
        .null_places(ty)
    }
}

/// The descent into one zeroed value.
struct ZeroedValue<'a> {
    program: &'a HirProgram,
    /// The definitions being read. An enum may hold itself, and what it is
    /// missing is already being answered further out.
    entered: Vec<TypeId>,
}

impl ZeroedValue<'_> {
    /// Listed without a wildcard: a new type has to say what its zero means.
    fn null_places(&mut self, ty: &HirType) -> Vec<FieldPath> {
        match ty {
            HirType::HeapOwned(_)
            | HirType::HeapShared(_)
            | HirType::HeapWeak(_)
            | HirType::Borrow(_)
            | HirType::ArenaRef(..)
            | HirType::String
            | HirType::Function(_)
            | HirType::Array {
                size: ArraySize::Dynamic,
                ..
            } => vec![FieldPath::default()],
            HirType::User(id) => self.null_places_of_definition(*id),
            HirType::Tuple(elements) => self.written_whole(elements),

            // Null is a value of these two: the type or the `unsafe` around it
            // says so.
            HirType::Nullable(_) | HirType::Ptr(_) => Vec::new(),
            HirType::Array { .. }
            | HirType::Future(_)
            | HirType::TraitObject { .. }
            | HirType::Vec { .. }
            | HirType::Range(_)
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
            | HirType::TypeParam(_)
            | HirType::Error => Vec::new(),
        }
    }

    fn null_places_of_definition(&mut self, id: TypeId) -> Vec<FieldPath> {
        if self.entered.contains(&id) {
            return Vec::new();
        }
        self.entered.push(id);
        let places = match self.program.type_def(id) {
            HirTypeDef::Struct { fields, .. } => FieldIndex::numbered(fields)
                .flat_map(|(index, field)| {
                    self.null_places(&field.ty)
                        .into_iter()
                        .map(move |place| place.inside_field(index))
                })
                .collect(),
            // The zero tag selects the variant numbered zero, payload included.
            HirTypeDef::Enum { variants, .. } => variants
                .iter()
                .find(|variant| variant.discriminant == 0)
                .map(|variant| self.written_whole(&variant.fields))
                .unwrap_or_default(),
            HirTypeDef::Alias { target, .. } => self.null_places(target),
            HirTypeDef::Class { .. } | HirTypeDef::Exception { .. } | HirTypeDef::Trait { .. } => {
                Vec::new()
            }
        };
        self.entered.pop();
        places
    }

    /// The value itself when any of `parts` misses a pointer.
    fn written_whole(&mut self, parts: &[HirType]) -> Vec<FieldPath> {
        let misses_one = parts.iter().any(|part| !self.null_places(part).is_empty());
        match misses_one {
            true => vec![FieldPath::default()],
            false => Vec::new(),
        }
    }
}

#[cfg(test)]
mod tests;

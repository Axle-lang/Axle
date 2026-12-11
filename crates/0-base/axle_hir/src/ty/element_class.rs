//! What the program knows about a class-shaped value, for the element
//! classifier that must tell a heap class from an inline type or a handle.
//!
//! The four answers travel together — every caller that can answer one holds
//! the program's type table, its trait set and its destructor registry — so
//! they are one named group rather than four positionals of the same closure
//! type (CONV-014). The struct lives under `ty` because each field answers a
//! **type** question; the array-element cleanup verdict consumes them.
//!
//! `HirType` alone cannot answer any of them: a `User(TypeId)` names a class, a
//! struct, an enum, an exception and a trait alike, and only the type table
//! says which. The answers are handed in as closures so this layer names no
//! definition.

use crate::ids::TypeId;

/// What the program knows about a class-shaped element.
pub struct ElementClassFacts<D, T, H, V> {
    /// Whether the class owns a destructor, explicit or synthesised.
    pub has_dtor: D,
    /// Whether the id names a trait rather than a concrete class.
    pub is_trait: T,
    /// Whether the id names a heap class whose instance lives behind a pointer
    /// — a class definition that is not a stdlib handle.
    pub is_heap_class: H,
    /// Whether the id names a struct, whose value is laid out in the slot
    /// itself.
    pub is_struct_value: V,
}

impl<D, T, H, V> ElementClassFacts<D, T, H, V>
where
    D: Fn(TypeId) -> bool,
    T: Fn(TypeId) -> bool,
    H: Fn(TypeId) -> bool,
    V: Fn(TypeId) -> bool,
{
    /// Apply the four answers to one class id.
    pub fn answers(&self, id: TypeId) -> ClassAnswers {
        ClassAnswers {
            has_dtor: (self.has_dtor)(id),
            is_trait: (self.is_trait)(id),
            is_heap_class: (self.is_heap_class)(id),
            is_struct_value: (self.is_struct_value)(id),
        }
    }
}

/// The four answers for one class id.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ClassAnswers {
    /// The class owns a destructor.
    pub has_dtor: bool,
    /// The id names a trait.
    pub is_trait: bool,
    /// The id names a heap class rather than an inline type or a handle.
    pub is_heap_class: bool,
    /// The id names a struct, laid out in the slot that holds it.
    pub is_struct_value: bool,
}

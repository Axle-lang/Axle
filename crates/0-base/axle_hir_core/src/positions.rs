//! Typed positions: where a member stands in the declaration that holds it.
//!
//! A position is counted from the declaration, where an id ([`crate::ids`]) is handed
//! out by a minter. Both are declared by `id!`, so a field cannot be read as a variant,
//! nor either as a count. [`MethodId`] is an id by its name and a position by its
//! value, the rank of a method in its type's list, so it is counted the same way.
//!
//! | Type | Counts | In |
//! |---|---|---|
//! | [`FieldIndex`] | the fields, inherited ones first | a class, a struct, a tuple, a variant's payload, a frame, a closure's environment |
//! | [`VariantIndex`] | the variants | an enum |
//! | [`TraitMethodIndex`] | the methods of the contract | a trait |
//! | [`TypeParamIndex`] | the type parameters | a generic class, trait or function |
//!
//! A position says nothing about bytes. The slot a field takes in the emitted struct is
//! `HirProgram::field_slots`' answer, and stays a plain number for LLVM.

use crate::ids::{id, MethodId};

/// A typed position, declared and counted.
macro_rules! position {
    ($(#[$attribute:meta])* $name:ident) => {
        id! {
            $(#[$attribute])*
            $name
        }

        counted!($name);
    };
}

/// The way in from a walk over the members, which counts in `usize`.
macro_rules! counted {
    ($name:ident) => {
        impl $name {
            /// The member `position`-th from zero, as `enumerate` or `position` counts.
            pub const fn at(position: usize) -> Self {
                Self::new(position as u32)
            }

            /// Every position of a declaration of `count` members, in order.
            pub fn first(count: usize) -> impl Iterator<Item = Self> {
                (0..count).map(Self::at)
            }

            /// Each of `members`, a declaration read in order, beside its position.
            pub fn numbered<T>(
                members: impl IntoIterator<Item = T>,
            ) -> impl Iterator<Item = (Self, T)> {
                members
                    .into_iter()
                    .enumerate()
                    .map(|(position, member)| (Self::at(position), member))
            }
        }
    };
}

counted!(MethodId);

position! {
    /// Position of a field in the value that holds it.
    ///
    /// A subclass starts with its base's fields, so an inherited field keeps its
    /// position in every subclass.
    FieldIndex
}

position! {
    /// Position of a variant in its enum's declaration: not its tag, which the source may
    /// choose.
    VariantIndex
}

position! {
    /// Position of a method in its trait's contract.
    TraitMethodIndex
}

position! {
    /// Position of a type parameter in the declaration it is written on. Two declarations
    /// number theirs apart, so equal positions name the same parameter only inside one.
    TypeParamIndex
}

#[cfg(test)]
mod tests {
    use super::FieldIndex;

    #[test]
    fn test_position_counted_by_a_walk_indexes_the_same_member() {
        let fields = ["x", "y", "z"];

        let y = fields
            .iter()
            .position(|name| *name == "y")
            .map(FieldIndex::at);

        assert_eq!(y, Some(FieldIndex::new(1)));
        assert_eq!(y.and_then(|field| fields.get(field.index())), Some(&"y"));
    }

    #[test]
    fn test_positions_of_a_declaration_follow_its_order() {
        let numbered: Vec<_> = FieldIndex::numbered(["x", "y"]).collect();

        assert_eq!(
            numbered,
            [(FieldIndex::new(0), "x"), (FieldIndex::new(1), "y")]
        );
        assert!(FieldIndex::first(2).eq(numbered.iter().map(|(field, _)| *field)));
        assert_eq!(FieldIndex::first(0).count(), 0);
    }

    #[test]
    fn test_position_is_printed_with_its_domain_and_displayed_bare() {
        let field = FieldIndex::new(3);

        assert_eq!(format!("{field:?}"), "FieldIndex(3)");
        assert_eq!(field.to_string(), "3");
    }
}

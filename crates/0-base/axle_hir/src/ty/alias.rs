//! Alias classification — which types LLVM may be told never alias each other.
//!
//! # Pipeline role
//!
//! A TBAA tag on a load is a **claim**: "this access never aliases an access
//! tagged differently". LLVM believes it and reorders on it, so a wrong class
//! is a miscompile with no diagnostic — not a lost optimisation. That makes the
//! partition a semantic fact about the type system, and it lives here rather
//! than in `axle_codegen`, which reads it (CONV-001).
//!
//! It also lives here for the reason every predicate in [`super::classify`]
//! does: both functions below are **total** matches with no wildcard arm, so a
//! new [`HirType`] variant stops the build until someone decides what it may
//! alias. The same classification written in codegen carried a `_ => Unknown`;
//! a new pointer-shaped variant would have fallen into it silently, which is
//! the safe direction *for that variant* and says nothing about the ones it
//! would then be wrongly disjoined from.
//!
//! # Two questions, deliberately different answers
//!
//! [`HirType::alias_class`] answers "what class does a *value* of this type
//! belong to" — used to tag a load or store. [`HirType::single_slot_alias_class`]
//! answers the stricter "does this type occupy exactly one scalar or pointer
//! slot, and if so which class" — used to describe one physical field in a
//! struct-path descriptor, where a multi-slot inline aggregate cannot be named
//! by a single leaf at a single offset. `Ptr(_)` and `Function(_)` differ
//! between the two on purpose: both lower to one opaque pointer slot (so they
//! are nameable as a field), but neither is reached through a load this
//! compiler tags today, so the value-side classification leaves them
//! unclassified rather than asserting disjointness it has not established.

use super::HirType;

/// The alias partition a value belongs to.
///
/// Every numeric width is its own class. Every pointer-shaped type collapses
/// onto [`AliasClass::Ptr`]: they are mutually may-alias, and disjoint from the
/// scalars. [`AliasClass::Unknown`] is the opt-out — a value carrying it is
/// assumed to alias everything, which is always sound and never useful.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AliasClass {
    I8,
    I16,
    I32,
    I64,
    F32,
    F64,
    Bool,
    Char,
    /// Every pointer-shaped type. They may alias one another and nothing else.
    Ptr,
    /// Unclassified: assumed to alias everything. A consumer skips tagging
    /// entirely rather than emitting a class that asserts nothing.
    Unknown,
}

/// The alias class of a machine integer: its **width**, never its signedness.
///
/// `u32` and `i32` describe the same four bytes, so a store through one and a
/// load through the other may alias. Handing them disjoint classes would let
/// TBAA hoist the load above the store — a miscompile with nothing to report
/// it. Width is therefore the whole of the question, which is also why a new
/// signedness needs no edit here.
fn int_width_class(kind: axle_common::IntKind) -> AliasClass {
    match kind.width() {
        axle_common::IntBits::B8 => AliasClass::I8,
        axle_common::IntBits::B16 => AliasClass::I16,
        axle_common::IntBits::B32 => AliasClass::I32,
        axle_common::IntBits::B64 => AliasClass::I64,
    }
}

impl HirType {
    /// The alias class of a *value* of this type.
    ///
    /// A static `T[N]` is an inline aggregate whose storage overlaps its own
    /// elements, so it stays [`AliasClass::Unknown`] — a `Ptr` tag would
    /// falsely disjoin the whole-array access from its element accesses. A
    /// dynamic `T[]` is a handle pointer into a separate heap region and shares
    /// `Ptr` soundly.
    ///
    /// A SIMD `Vec { elem, lanes }` takes its **lane** class (`f32x4` → `F32`),
    /// never a fresh disjoint one: a vector load legitimately overlaps scalar
    /// loads of the same lane type (`f32x4` over an `f32[]`), so it must
    /// may-alias them while staying disjoint from unrelated primitives. This is
    /// clang's "vector aliases its element" rule. Lanes are always scalar
    /// primitives, so the recursion terminates on a concrete class.
    pub fn alias_class(&self) -> AliasClass {
        match self {
            // Every machine integer answers through its **width**, and
            // deliberately not its signedness — see [`int_width_class`].
            HirType::I8
            | HirType::I16
            | HirType::I32
            | HirType::I64
            | HirType::U8
            | HirType::U16
            | HirType::U32
            | HirType::U64 => self.int_kind().map_or(AliasClass::Unknown, int_width_class),
            HirType::F32 => AliasClass::F32,
            HirType::F64 => AliasClass::F64,
            HirType::Bool => AliasClass::Bool,
            HirType::Char => AliasClass::Char,
            HirType::HeapOwned(_)
            | HirType::HeapShared(_)
            | HirType::HeapWeak(_)
            | HirType::Borrow(_)
            | HirType::ArenaRef(..)
            | HirType::Nullable(_)
            | HirType::String => AliasClass::Ptr,
            HirType::Array { size, .. } => match size {
                super::ArraySize::Dynamic => AliasClass::Ptr,
                super::ArraySize::Static(_) => AliasClass::Unknown,
            },
            HirType::Vec { elem, .. } => elem.alias_class(),
            // Unclassified on the value side. `Ptr`/`Function` are single
            // pointer slots and *are* classified as fields (see
            // `single_slot_alias_class`), but no load this compiler tags is
            // reached through them, so asserting disjointness here would buy
            // nothing and risk everything.
            HirType::Ptr(_)
            | HirType::Function(_)
            | HirType::Unit
            | HirType::Tuple(_)
            | HirType::Task(_)
            | HirType::Future(_)
            | HirType::Range(_)
            | HirType::User(_)
            | HirType::TypeParam(_)
            | HirType::Error => AliasClass::Unknown,
        }
    }

    /// The alias class of this type **as one physical struct field**, or `None`
    /// when it does not occupy exactly one scalar / pointer slot.
    ///
    /// Stricter than [`alias_class`](Self::alias_class) by design: a
    /// struct-path descriptor must name every physical field by a class whose
    /// extent is a single slot at a single offset. A SIMD `Vec`, a static
    /// array, a tuple, a `Range`, a tagged `Nullable<scalar>` and an inline
    /// user struct are all multi-slot inline aggregates, so they return `None`
    /// and force the whole enclosing struct back to the flat scheme rather than
    /// risk mis-describing one field.
    ///
    /// A `Nullable<T>` over a pointer-shaped inner lowers to one opaque `ptr`
    /// (null is the sentinel); a `Nullable<scalar>` lowers to a tagged
    /// `{ i1, T }` pair and is therefore an aggregate.
    pub fn single_slot_alias_class(&self) -> Option<AliasClass> {
        match self {
            // Same width rule as [`alias_class`]: a `u32` field and an `i32`
            // field at the same offset are the same four bytes.
            HirType::I8
            | HirType::I16
            | HirType::I32
            | HirType::I64
            | HirType::U8
            | HirType::U16
            | HirType::U32
            | HirType::U64 => self.int_kind().map(int_width_class),
            HirType::F32 => Some(AliasClass::F32),
            HirType::F64 => Some(AliasClass::F64),
            HirType::Bool => Some(AliasClass::Bool),
            HirType::Char => Some(AliasClass::Char),
            HirType::HeapOwned(_)
            | HirType::HeapShared(_)
            | HirType::HeapWeak(_)
            | HirType::Borrow(_)
            | HirType::ArenaRef(..)
            | HirType::String
            | HirType::Ptr(_)
            | HirType::Function(_) => Some(AliasClass::Ptr),
            // A nullable is one slot exactly when its payload is a pointer,
            // so ask the payload rather than testing for a scalar: the
            // tagged `{ i1, T }` form covers every non-pointer inner —
            // the value primitives and, since a `struct` has no null to
            // reserve either, the value types. Asking `is this a scalar`
            // answered `Ptr` for a `Nullable<struct>`, describing an
            // inline aggregate as a pointer field.
            HirType::Nullable(inner) => {
                matches!(inner.single_slot_alias_class(), Some(AliasClass::Ptr))
                    .then_some(AliasClass::Ptr)
            }
            HirType::Array { size, .. } => match size {
                super::ArraySize::Dynamic => Some(AliasClass::Ptr),
                super::ArraySize::Static(_) => None,
            },
            HirType::Vec { .. }
            | HirType::Unit
            | HirType::Tuple(_)
            | HirType::Task(_)
            | HirType::Future(_)
            | HirType::Range(_)
            | HirType::User(_)
            | HirType::TypeParam(_)
            | HirType::Error => None,
        }
    }
}

#[cfg(test)]
mod tests {

    /// The alias class of an integer is its width, and a signedness flip must
    /// not move it. Two kinds of one width describe the same bytes, so
    /// disjoint classes would let TBAA reorder a store past a load of the same
    /// address — silently.
    #[test]
    fn test_alias_class_of_an_integer_ignores_signedness() {
        for kind in axle_common::IntKind::ALL {
            assert_eq!(
                super::int_width_class(kind),
                super::int_width_class(kind.flip_sign()),
                "{kind:?} and its signed sibling took different alias classes"
            );
        }
    }

    /// And two *different* widths must not share one, or the classes stop
    /// buying any disjointness at all.
    #[test]
    fn test_alias_class_separates_the_integer_widths() {
        let classes: Vec<_> = axle_common::IntBits::ALL
            .into_iter()
            .map(|b| super::int_width_class(axle_common::IntKind::of(b, true)))
            .collect();
        let mut seen = classes.clone();
        seen.sort_by_key(|c| format!("{c:?}"));
        seen.dedup_by_key(|c| format!("{c:?}"));
        assert_eq!(seen.len(), classes.len(), "two widths share a class");
    }
    use super::*;
    use crate::ty::ArraySize;

    #[test]
    fn test_alias_class_unclassified_type_opts_out() {
        // The safe answer: a value assumed to alias everything. A consumer
        // skips tagging rather than asserting a disjointness it cannot back.
        assert_eq!(HirType::Unit.alias_class(), AliasClass::Unknown);
    }

    #[test]
    fn test_alias_class_vec_takes_its_lane_class() {
        let f32x4 = HirType::Vec {
            elem: Box::new(HirType::F32),
            lanes: 4,
        };
        let i32x8 = HirType::Vec {
            elem: Box::new(HirType::I32),
            lanes: 8,
        };
        assert_eq!(
            f32x4.alias_class(),
            HirType::F32.alias_class(),
            "a vector load over an f32[] must may-alias the scalar accesses"
        );
        assert_ne!(
            f32x4.alias_class(),
            i32x8.alias_class(),
            "distinct lane types stay distinct classes"
        );
        assert!(
            !matches!(f32x4.alias_class(), AliasClass::Ptr | AliasClass::Unknown),
            "a Vec is a value, not a pointer, and must keep its disjointness"
        );
    }

    #[test]
    fn test_alias_class_static_array_stays_unknown_dynamic_is_a_pointer() {
        // The one asymmetry that matters: a `T[N]`'s storage overlaps its own
        // elements, so tagging it `Ptr` would falsely disjoin the whole-array
        // access from the element accesses.
        assert_eq!(
            HirType::Array {
                elem: Box::new(HirType::I32),
                size: ArraySize::Static(8),
            }
            .alias_class(),
            AliasClass::Unknown
        );
        assert_eq!(
            HirType::Array {
                elem: Box::new(HirType::I32),
                size: ArraySize::Dynamic,
            }
            .alias_class(),
            AliasClass::Ptr
        );
    }

    #[test]
    fn test_single_slot_alias_class_rejects_every_inline_aggregate() {
        assert_eq!(
            HirType::I32.single_slot_alias_class(),
            Some(AliasClass::I32)
        );
        assert_eq!(
            HirType::String.single_slot_alias_class(),
            Some(AliasClass::Ptr)
        );
        assert_eq!(
            HirType::Nullable(Box::new(HirType::HeapOwned(Box::new(HirType::I32))))
                .single_slot_alias_class(),
            Some(AliasClass::Ptr),
            "nullable over a pointer is one opaque ptr slot — null is the sentinel"
        );
        // The error case: every multi-slot shape must opt the struct out.
        assert_eq!(
            HirType::Nullable(Box::new(HirType::I32)).single_slot_alias_class(),
            None,
            "nullable over a scalar lowers to a tagged {{ i1, T }} pair"
        );
        assert_eq!(
            HirType::Vec {
                elem: Box::new(HirType::F32),
                lanes: 4,
            }
            .single_slot_alias_class(),
            None
        );
        assert_eq!(
            HirType::Array {
                elem: Box::new(HirType::I32),
                size: ArraySize::Static(8),
            }
            .single_slot_alias_class(),
            None
        );
        assert_eq!(
            HirType::Tuple(vec![HirType::I32, HirType::I32].into()).single_slot_alias_class(),
            None
        );
    }

    #[test]
    fn test_alias_class_unsigned_shares_the_signed_width_class() {
        // The verdict that keeps TBAA sound: `u32` and `i32` name the same
        // four bytes, so a store through one and a load through the other
        // must be allowed to alias. Give the unsigned widths a class of their
        // own and this goes red — and the miscompile it would let through
        // (a hoisted load past a store to the same address) reports nothing.
        for (signed, unsigned) in [
            (HirType::I8, HirType::U8),
            (HirType::I16, HirType::U16),
            (HirType::I32, HirType::U32),
            (HirType::I64, HirType::U64),
        ] {
            assert_eq!(
                signed.alias_class(),
                unsigned.alias_class(),
                "{signed:?} and {unsigned:?} occupy the same bytes"
            );
            assert_eq!(
                signed.single_slot_alias_class(),
                unsigned.single_slot_alias_class(),
                "{signed:?} and {unsigned:?} as one struct field"
            );
        }
    }

    #[test]
    fn test_alias_class_widths_stay_disjoint_from_each_other() {
        // The other half: collapsing signedness must not collapse width. Four
        // distinct classes across the eight integers, not one.
        let classes: Vec<_> = [HirType::U8, HirType::U16, HirType::U32, HirType::U64]
            .iter()
            .map(HirType::alias_class)
            .collect();
        for (i, a) in classes.iter().enumerate() {
            for b in &classes[i + 1..] {
                assert_ne!(a, b, "two widths must not share an alias class");
            }
        }
    }

    #[test]
    fn test_a_pointer_field_is_nameable_even_though_its_value_is_unclassified() {
        // The deliberate divergence between the two questions, pinned so it
        // reads as a decision rather than an oversight.
        let raw = HirType::Ptr(Some(Box::new(HirType::I32)));
        assert_eq!(raw.alias_class(), AliasClass::Unknown);
        assert_eq!(raw.single_slot_alias_class(), Some(AliasClass::Ptr));
    }
}

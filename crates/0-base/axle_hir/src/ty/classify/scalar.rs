//! Scalar classification of [`HirType`]: machine integers, floats, `bool`,
//! `string`, and the value primitives.
//!
//! Entry invariant: a fully-resolved type. Exit invariant: each predicate is an
//! exhaustive `match` (or derived from one), so a new variant must be classified
//! here before the crate compiles.

use axle_common::IntKind;

use crate::expr::ScalarSignedness;
use crate::ty::{ArraySize, HirType};

impl HirType {
    /// The machine integer this type *is*, or `None` when it is not one.
    ///
    /// **The single mapping from the language's type enum onto the value
    /// algebra.** Six phases need an integer type's width and signedness — the
    /// literal-range check, the interval domain, the alias classifier, the CSE
    /// fingerprint, instruction selection, and the diagnostics that print a
    /// range back — and each one that answers from its own `match` is a chance
    /// to disagree. Two of those disagreements are silent: a fingerprint that
    /// merges two trees which are not the same value, and an alias class that
    /// lets TBAA reorder a store past a load of the same bytes.
    ///
    /// So they all route through here, and [`axle_common::IntKind`] carries the
    /// answer. `Bool` and `Char` are deliberately **not** integers by this
    /// question: they lower to `i1` and a codepoint, they are not arithmetic
    /// types, and admitting them would hand the callers above a width to do
    /// arithmetic on that the language does not offer.
    ///
    /// Enumerated with no wildcard, so a new scalar variant fails to compile
    /// here until someone says what machine integer it is — or that it is none.
    pub fn int_kind(&self) -> Option<IntKind> {
        match self {
            HirType::I8 => Some(IntKind::I8),
            HirType::I16 => Some(IntKind::I16),
            HirType::I32 => Some(IntKind::I32),
            HirType::I64 => Some(IntKind::I64),
            HirType::U8 => Some(IntKind::U8),
            HirType::U16 => Some(IntKind::U16),
            HirType::U32 => Some(IntKind::U32),
            HirType::U64 => Some(IntKind::U64),
            HirType::Bool
            | HirType::Char
            | HirType::F32
            | HirType::F64
            | HirType::Unit
            | HirType::String
            | HirType::ArenaRef(..)
            | HirType::HeapOwned(_)
            | HirType::HeapShared(_)
            | HirType::HeapWeak(_)
            | HirType::Borrow(_)
            | HirType::Ptr(_)
            | HirType::Array { .. }
            | HirType::Nullable(_)
            | HirType::Tuple(_)
            | HirType::Function(_)
            | HirType::Future(_)
            | HirType::Range(_)
            | HirType::Vec { .. }
            | HirType::User(_)
            | HirType::TraitObject { .. }
            | HirType::TypeParam(_)
            | HirType::Error => None,
        }
    }

    /// The scalar-integer signedness the instruction selection must use
    /// for an operation whose operands have this type — the single
    /// producer of the [`ScalarSignedness`] stamp, called by sema's
    /// `hir_analyses::scalar_signedness` and never by codegen (codegen
    /// reads the stamped field, CONV-001).
    ///
    /// Derived from [`int_kind`](Self::int_kind) rather than enumerated a
    /// second time: the signedness of a type and the width of a type are one
    /// fact, and two lists answering it are two chances to disagree — here the
    /// disagreement is a `udiv` where the program meant `sdiv`, which is a
    /// wrong answer with no diagnostic. A new variant still has to be
    /// classified, because `int_kind` is the exhaustive match.
    ///
    /// A `Vec` answers for its lane: `u32x16` is unsigned exactly as `u32` is,
    /// and the lane is what picks `lshr` over `ashr` on a vector `>>`. The
    /// inert default here would stamp a signed shift on every unsigned vector.
    ///
    /// Everything else that is not a machine integer answers
    /// [`ScalarSignedness::Signed`] as an inert default: `Bool` (`i1`) and
    /// `Char` (a non-negative codepoint) reconcile through the signed path,
    /// and for floats / non-scalars the witness is meaningless.
    pub fn scalar_signedness(&self) -> ScalarSignedness {
        if let HirType::Vec { elem, .. } = self {
            return elem.scalar_signedness();
        }
        match self.int_kind() {
            Some(kind) if !kind.is_signed() => ScalarSignedness::Unsigned,
            Some(_) | None => ScalarSignedness::Signed,
        }
    }

    /// `true` for any machine-integer primitive.
    ///
    /// Derived from [`int_kind`](Self::int_kind) rather than enumerated a
    /// second time, so the exhaustiveness lives in one place: a new `HirType`
    /// variant breaks compilation until someone says which machine integer it
    /// is, or that it is none. Two lists could answer differently, and a silent
    /// `false` for an integer-shaped variant corrupts `const_fold` and
    /// `assignability` widening with no diagnostic.
    pub fn is_integer(&self) -> bool {
        self.int_kind().is_some()
    }

    /// `true` for `f32` or `f64`.
    ///
    /// Enumerated (no `matches!`) so a future float variant must be
    /// classified here explicitly rather than defaulting to `false`.
    pub fn is_float(&self) -> bool {
        match self {
            HirType::F32 | HirType::F64 => true,
            HirType::I8
            | HirType::I16
            | HirType::I32
            | HirType::I64
            | HirType::U8
            | HirType::U16
            | HirType::U32
            | HirType::U64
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
            | HirType::Function(_)
            | HirType::Future(_)
            | HirType::Nullable(_)
            | HirType::Range(_)
            | HirType::Vec { .. }
            | HirType::User(_)
            | HirType::TraitObject { .. }
            | HirType::TypeParam(_)
            | HirType::Error => false,
        }
    }

    /// `true` if the type is numeric (integer or float).
    pub fn is_numeric(&self) -> bool {
        self.is_integer() || self.is_float()
    }

    /// `true` for `Bool`.
    ///
    /// Enumerated (no `matches!`) so a new variant cannot silently
    /// answer `false` without an explicit decision at this site.
    pub fn is_bool(&self) -> bool {
        match self {
            HirType::Bool => true,
            HirType::I8
            | HirType::I16
            | HirType::I32
            | HirType::I64
            | HirType::U8
            | HirType::U16
            | HirType::U32
            | HirType::U64
            | HirType::F32
            | HirType::F64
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
            | HirType::Function(_)
            | HirType::Future(_)
            | HirType::Nullable(_)
            | HirType::Range(_)
            | HirType::Vec { .. }
            | HirType::User(_)
            | HirType::TraitObject { .. }
            | HirType::TypeParam(_)
            | HirType::Error => false,
        }
    }

    /// `true` for `String`.
    ///
    /// Enumerated (no `matches!`) so a new variant cannot silently
    /// answer `false` without an explicit decision at this site.
    pub fn is_string(&self) -> bool {
        match self {
            HirType::String => true,
            HirType::I8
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
            | HirType::ArenaRef(..)
            | HirType::HeapOwned(_)
            | HirType::HeapShared(_)
            | HirType::HeapWeak(_)
            | HirType::Borrow(_)
            | HirType::Ptr(_)
            | HirType::Array { .. }
            | HirType::Tuple(_)
            | HirType::Function(_)
            | HirType::Future(_)
            | HirType::Nullable(_)
            | HirType::Range(_)
            | HirType::Vec { .. }
            | HirType::User(_)
            | HirType::TraitObject { .. }
            | HirType::TypeParam(_)
            | HirType::Error => false,
        }
    }
    /// Scalar types passed by value with no aliasing potential —
    /// integers, floats, chars, booleans, `Unit`, and the `Error`
    /// sentinel. A callee receiving one of these cannot reach a
    /// caller-visible address through the argument.
    pub fn is_by_value_scalar(&self) -> bool {
        match self {
            HirType::I8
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
            | HirType::Error => true,
            HirType::String
            | HirType::ArenaRef(..)
            | HirType::HeapOwned(_)
            | HirType::HeapShared(_)
            | HirType::HeapWeak(_)
            | HirType::Borrow(_)
            | HirType::Ptr(_)
            | HirType::Array { .. }
            | HirType::Tuple(_)
            | HirType::Function(_)
            | HirType::Future(_)
            | HirType::Nullable(_)
            | HirType::Range(_)
            | HirType::Vec { .. }
            | HirType::User(_)
            | HirType::TraitObject { .. }
            | HirType::TypeParam(_) => false,
        }
    }

    /// `true` for the value primitives and the inline aggregates that, wrapped
    /// in `T | null`, need the tagged `{ i1, T }` representation: their value
    /// space has no spare null sentinel (every bit pattern, `0` included, is
    /// valid), so a present flag must ride alongside the payload. Pointer-shaped
    /// inners (`String`, classes, heap wrappers) instead use the opaque
    /// pointer (null pointer = sentinel) and return `false`; so does `Unit`
    /// (`Nullable<Unit>` is the bare `null` literal's floor, never stored).
    ///
    /// **This is not the whole representation question.** A value *type* —
    /// a `struct` or an `enum` — is equally unable to spare a null and is
    /// equally tagged, but it is spelled `User(id)` exactly like a class,
    /// and telling the two apart needs the type *definition*, which a
    /// `HirType` cannot reach. The full verdict therefore lives on the
    /// program-aware sibling `HirTypeMapper::is_tagged_nullable_inner`
    /// (codegen) and its sema mirror in `param_abi_attrs`; this predicate
    /// answers the half a `HirType` alone can: the primitives and the aggregates
    /// whose type says they are inline.
    ///
    /// Defined via [`is_numeric`](Self::is_numeric) so a future numeric
    /// scalar is classified at that single enumerated site.
    pub fn is_tagged_nullable_inner(&self) -> bool {
        self.is_value_primitive() || self.is_inline_aggregate()
    }

    /// `true` for the aggregates laid out inline whose type alone says so: a
    /// tuple, a static `T[N]`, a function value (the `{ code, environment }`
    /// pair) and a SIMD vector. Like a `struct`, none has a bit pattern to
    /// spare, so a `T | null` over one carries its present flag alongside.
    pub fn is_inline_aggregate(&self) -> bool {
        matches!(
            self,
            HirType::Tuple(_)
                | HirType::Array {
                    size: ArraySize::Static(_),
                    ..
                }
                | HirType::Function(_)
                | HirType::Vec { .. }
        )
    }
    /// `true` while the front end has not settled what this type is:
    /// the `Unit` a literal carries before its slot is known, and the
    /// `Error` a failed resolution leaves behind.
    ///
    /// The typing rules read it as an *allowance*: a binary operator
    /// checks its operands are integers **or** deferred, so an operand
    /// whose type is still open is not reported a second time for the
    /// shape it does not have yet. The first diagnostic is the one that
    /// says something.
    pub fn is_deferred(&self) -> bool {
        matches!(self, HirType::Unit | HirType::Error)
    }

    /// `true` for the scalar value primitives — every numeric width, plus
    /// `bool` and `char`.
    ///
    /// The set that is *its own* value: one register wide, copied by
    /// assignment, owning nothing and so needing no teardown. `Unit` is
    /// out (it carries no value to speak of) and so is `Error` (a
    /// placeholder sema must have replaced), which is what separates this
    /// from [`is_by_value_scalar`](Self::is_by_value_scalar) — that one
    /// answers "does this cross an ABI boundary by value", a question
    /// both of those do have an answer to.
    ///
    /// Defined via [`is_numeric`](Self::is_numeric) so a future numeric
    /// scalar is classified at that single enumerated site.
    pub fn is_value_primitive(&self) -> bool {
        self.is_numeric() || matches!(self, HirType::Bool | HirType::Char)
    }
}

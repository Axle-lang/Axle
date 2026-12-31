//! Scalar classification of [`HirType`]: machine integers, floats, `bool`,
//! `string`, and the value primitives.
//!
//! Entry invariant: a fully-resolved type. Exit invariant: each predicate is an
//! exhaustive `match` (or derived from one), so a new variant must be classified
//! here before the crate compiles.

use axle_common::IntKind;

use crate::ty::{ArraySize, HirType, ScalarSignedness};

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
            // A window narrows the values, never the layout.
            HirType::Bounded { base, .. } => base.int_kind(),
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
    /// classified, because [`Self::int_kind`] is the exhaustive match.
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
    /// second time, so the exhaustiveness lives in one place: a new [`HirType`]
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
            HirType::Bounded { .. }
            | HirType::I8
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

    /// `true` for `f32`, `f64`, or a vector of them.
    pub fn is_float_or_float_vector(&self) -> bool {
        if let HirType::Vec { elem, .. } = self {
            return elem.is_float();
        }
        self.is_float()
    }

    /// `true` when a value of this type would fill the integer slot `slot` only
    /// by an implicit float-to-int conversion, which loses the fraction and
    /// leaves the rounding unnamed. The one place the rule is stated: every
    /// site that refuses the flow asks it, so none words the refusal alone.
    pub fn is_float_into_integer(&self, slot: &HirType) -> bool {
        self.is_float() && slot.is_integer()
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
    /// A `Future<T>` is tagged although no task is numbered `0`: a null is then a
    /// flag or a null pointer everywhere, and no reader meets a third form.
    ///
    /// **This is not the whole representation question.** A value *type* — a
    /// `struct` or an `enum` — is equally unable to spare a null and is equally
    /// tagged, but it is spelled `User(id)` exactly like a class, and telling
    /// the two apart needs the type *definition*, which a [`HirType`] cannot
    /// reach. The full verdict therefore lives on the program-aware sibling
    /// `HirTypeMapper::is_tagged_nullable_inner` (codegen) and its sema mirror
    /// in `param_abi_attrs`; this predicate answers the half a [`HirType`]
    /// alone can: the primitives and the aggregates whose type says they are
    /// inline.
    ///
    /// Defined via [`is_value_primitive`](Self::is_value_primitive) and
    /// [`is_inline_aggregate`](Self::is_inline_aggregate), so each shape is
    /// classified at one enumerated site.
    pub fn is_tagged_nullable_inner(&self) -> bool {
        self.is_value_primitive() || self.is_inline_aggregate() || self.is_future_handle()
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

    /// `true` for a primitive or `void`: a value that names no storage, whatever
    /// the program declares.
    ///
    /// The type alone cannot see through a struct or an enum, so `false` only says
    /// that the declarations of the program must be read too.
    pub fn is_primitive_or_void(&self) -> bool {
        self.is_value_primitive() || matches!(self, HirType::Unit)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ids::TypeId;
    use crate::ty::{FnAbi, FunctionSig};

    const CLASS: TypeId = TypeId::new(3);
    const STATIC_LEN: u64 = 2;

    fn boxed(ty: HirType) -> Box<HirType> {
        Box::new(ty)
    }

    fn unit_function() -> HirType {
        HirType::Function(FunctionSig {
            params: Vec::new(),
            return_type: boxed(HirType::Unit),
            is_variadic: false,
            abi: FnAbi::Axle,
        })
    }

    #[test]
    fn test_int_kind_maps_each_machine_integer_to_its_width_and_sign() {
        assert_eq!(HirType::I8.int_kind(), Some(IntKind::I8));
        assert_eq!(HirType::I16.int_kind(), Some(IntKind::I16));
        assert_eq!(HirType::I32.int_kind(), Some(IntKind::I32));
        assert_eq!(HirType::I64.int_kind(), Some(IntKind::I64));
        assert_eq!(HirType::U8.int_kind(), Some(IntKind::U8));
        assert_eq!(HirType::U16.int_kind(), Some(IntKind::U16));
        assert_eq!(HirType::U32.int_kind(), Some(IntKind::U32));
        assert_eq!(HirType::U64.int_kind(), Some(IntKind::U64));
    }

    #[test]
    fn test_int_kind_non_integer_shapes_have_no_machine_width() {
        for ty in [
            HirType::Bool,
            HirType::Char,
            HirType::F32,
            HirType::F64,
            HirType::Unit,
            HirType::String,
            HirType::Nullable(boxed(HirType::I32)),
            HirType::Vec {
                elem: boxed(HirType::I32),
                lanes: 4,
            },
        ] {
            assert_eq!(ty.int_kind(), None, "{ty:?} is not a machine integer");
        }
    }

    #[test]
    fn test_is_float_into_integer_only_for_a_float_flowing_into_an_integer() {
        assert!(HirType::F64.is_float_into_integer(&HirType::I32));
        assert!(HirType::F32.is_float_into_integer(&HirType::U8));
        assert!(!HirType::I32.is_float_into_integer(&HirType::F64));
        assert!(!HirType::F32.is_float_into_integer(&HirType::F64));
        assert!(!HirType::I64.is_float_into_integer(&HirType::I32));
    }

    #[test]
    fn test_is_float_only_for_f32_and_f64() {
        assert!(HirType::F32.is_float());
        assert!(HirType::F64.is_float());
        for ty in [
            HirType::I64,
            HirType::Bool,
            HirType::Char,
            HirType::Nullable(boxed(HirType::F64)),
            HirType::Vec {
                elem: boxed(HirType::F32),
                lanes: 4,
            },
        ] {
            assert!(!ty.is_float(), "{ty:?} is not a float");
        }
    }

    #[test]
    fn test_is_numeric_admits_integers_and_floats_refuses_bool_and_char() {
        for ty in [HirType::I32, HirType::U64, HirType::F32] {
            assert!(ty.is_numeric(), "{ty:?} is numeric");
        }
        for ty in [
            HirType::Bool,
            HirType::Char,
            HirType::Unit,
            HirType::Nullable(boxed(HirType::I32)),
        ] {
            assert!(!ty.is_numeric(), "{ty:?} is not numeric");
        }
    }

    #[test]
    fn test_is_bool_only_for_bool() {
        assert!(HirType::Bool.is_bool());
        for ty in [
            HirType::I8,
            HirType::U8,
            HirType::Char,
            HirType::Unit,
            HirType::Nullable(boxed(HirType::Bool)),
        ] {
            assert!(!ty.is_bool(), "{ty:?} is not bool");
        }
    }

    #[test]
    fn test_is_string_only_for_string() {
        assert!(HirType::String.is_string());
        for ty in [
            HirType::HeapOwned(boxed(HirType::String)),
            HirType::Nullable(boxed(HirType::String)),
            HirType::Char,
            HirType::Unit,
        ] {
            assert!(!ty.is_string(), "{ty:?} is not string");
        }
    }

    /// `Unit` and `Error` are by-value at an ABI boundary but are not value
    /// primitives, so the two predicates must keep answering differently for them.
    #[test]
    fn test_is_by_value_scalar_admits_scalars_unit_and_error() {
        for ty in [
            HirType::I8,
            HirType::U64,
            HirType::F32,
            HirType::Bool,
            HirType::Char,
            HirType::Unit,
            HirType::Error,
        ] {
            assert!(ty.is_by_value_scalar(), "{ty:?} crosses by value");
        }
        for ty in [
            HirType::String,
            HirType::Nullable(boxed(HirType::I32)),
            HirType::Ptr(None),
            HirType::Tuple(vec![HirType::I32].into()),
            HirType::Range(boxed(HirType::I32)),
        ] {
            assert!(!ty.is_by_value_scalar(), "{ty:?} is not a by-value scalar");
        }
    }

    #[test]
    fn test_is_value_primitive_numeric_bool_and_char_only() {
        for ty in [HirType::I32, HirType::F64, HirType::Bool, HirType::Char] {
            assert!(ty.is_value_primitive(), "{ty:?} is a value primitive");
        }
        for ty in [
            HirType::Unit,
            HirType::Error,
            HirType::String,
            HirType::Nullable(boxed(HirType::I32)),
            HirType::Vec {
                elem: boxed(HirType::I32),
                lanes: 4,
            },
        ] {
            assert!(!ty.is_value_primitive(), "{ty:?} is not a value primitive");
        }
    }

    #[test]
    fn test_is_deferred_only_for_unit_and_error() {
        assert!(HirType::Unit.is_deferred());
        assert!(HirType::Error.is_deferred());
        for ty in [
            HirType::I32,
            HirType::Bool,
            HirType::String,
            HirType::Nullable(boxed(HirType::Unit)),
        ] {
            assert!(!ty.is_deferred(), "{ty:?} is settled");
        }
    }

    /// A SIMD vector and a function value are inline aggregates with no spare
    /// bit pattern, so a `T | null` over them needs the present flag.
    #[test]
    fn test_is_tagged_nullable_inner_simd_vector_and_function_are_tagged() {
        let vector = HirType::Vec {
            elem: boxed(HirType::F32),
            lanes: 8,
        };
        assert!(vector.is_tagged_nullable_inner());
        assert!(unit_function().is_tagged_nullable_inner());
        let dynamic = HirType::Array {
            elem: boxed(HirType::I32),
            size: ArraySize::Dynamic,
        };
        assert!(!dynamic.is_tagged_nullable_inner());
    }

    #[test]
    fn test_is_inline_aggregate_tuple_static_array_function_and_vector() {
        for ty in [
            HirType::Tuple(vec![HirType::I32].into()),
            HirType::Array {
                elem: boxed(HirType::I32),
                size: ArraySize::Static(STATIC_LEN),
            },
            unit_function(),
            HirType::Vec {
                elem: boxed(HirType::I32),
                lanes: 4,
            },
        ] {
            assert!(ty.is_inline_aggregate(), "{ty:?} is inline");
        }
        for ty in [
            HirType::Array {
                elem: boxed(HirType::I32),
                size: ArraySize::Dynamic,
            },
            HirType::String,
            HirType::User(CLASS),
            HirType::Nullable(boxed(HirType::Tuple(Vec::new().into()))),
        ] {
            assert!(!ty.is_inline_aggregate(), "{ty:?} is not inline");
        }
    }
}

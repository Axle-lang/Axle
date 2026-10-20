//! Boolean type predicates on [`HirType`] — the "is this a …?" half of
//! the type model (`is_integer`, `is_pointer_like`, `is_freeable`, …).
//!
//! Entry invariant: the input is a fully-resolved `HirType` (no
//! `Inferred`). Exit invariant: every predicate is a total `match` over
//! the enum (no `matches!` whitelist, no wildcard) so adding a variant
//! breaks compilation here and forces an explicit verdict — this is what
//! keeps the "sema decides, codegen reads" contract honest: a new
//! variant cannot silently default to `false` and slip a fact past a
//! shape decision. Sibling of [`super::dimension`] (ABI / size / layout
//! classification).

use std::iter;

use axle_common::IntKind;

use super::HirType;
use crate::expr::{ProvenAlign, ScalarSignedness};
use crate::ids::TypeId;
use crate::ty::ArraySize;

/// How one payload field of a payload-bearing enum is released at scope exit.
///
/// The answer to *both* halves of the teardown question — whether the field
/// owns anything, and by which of the five mechanisms it is released — so the
/// two cannot be answered separately and disagree. Produced solely by
/// [`HirType::enum_payload_drop`]; read by the enum-declaration gate, the
/// `drop_insertion` collector, and codegen's `DropEnumPayload` lowering.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum EnumPayloadDrop {
    /// Owns nothing: a scalar, a borrow, an inline `T[N]`, a boxed non-class
    /// `HeapOwned`. The variant falls through the teardown `switch`.
    None,
    /// A `string` — free its buffer with `axle_string_free`.
    StringFree,
    /// An owning object pointer `HeapOwned<User>` — run the class destructor
    /// (when it has one), then free the allocation. Carries the class so the
    /// emit site resolves the destructor without re-peeling the type.
    Object(TypeId),
    /// A `Shared<T>` — a strong `RefcountDec` (destructor then
    /// `axle_shared_free` on the last drop).
    SharedDec,
    /// A `Weak<T>` — a null-safe `axle_weak_decrement`.
    WeakDec,
    /// A dynamic `T[]` — the per-element cleanup walk, then the tier-correct
    /// buffer free.
    DynArray,
}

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

    /// `true` for a payload field type whose value owns a heap resource
    /// the enum's tag-keyed `DropEnumPayload` must release at scope exit:
    /// `String` (freed by `axle_string_free`), an owning object pointer
    /// `HeapOwned<User>` (freed by its dtor-then-free), a `Shared<T>` /
    /// `Weak<T>` reference (a strong `RefcountDec` / a `WeakDec`), and a
    /// dynamic `T[]` buffer (a per-element walk then a tier-correct free). A
    /// scalar payload owns nothing and returns `false`, as does a static
    /// `T[N]` (inline, no allocation).
    ///
    /// Single source of truth: the enum-declaration gate
    /// (`type_def::enum_`), the `drop_insertion` owning-enum collector, and
    /// the codegen `drop_enum` variant collector all key off this one
    /// predicate, so the three sites can never disagree on which payload
    /// fields carry a resource (a disagreement would leak or double-free).
    ///
    /// Derived from [`enum_payload_drop`](Self::enum_payload_drop) rather than
    /// matching on its own: *which* fields own a resource and *how each is
    /// released* are the same question asked twice, and answering it twice
    /// invites the two answers to drift.
    pub fn enum_payload_owns_resource(&self) -> bool {
        !matches!(self.enum_payload_drop(), EnumPayloadDrop::None)
    }

    /// How a payload field of this type is released by the enum's tag-keyed
    /// `DropEnumPayload` at scope exit — the teardown *shape*, not merely
    /// whether one is needed.
    ///
    /// # Why this returns a shape and not a bool
    ///
    /// Codegen needs the shape (free a string? run a dtor? decrement a
    /// refcount? walk an array?) and every other consumer needs only "does it
    /// own anything". Two functions deriving the same partition would diverge
    /// into a `DropEnumPayload` that frees nothing — a silent leak. One
    /// function returning the shape, with the predicate above as its
    /// projection, makes the disagreement unrepresentable.
    ///
    /// Enumerated with no wildcard, so a future pointer variant must be
    /// classified here explicitly before it can slip into a payload.
    pub fn enum_payload_drop(&self) -> EnumPayloadDrop {
        match self {
            HirType::String => EnumPayloadDrop::StringFree,
            // An owning object pointer carries a heap allocation (and a
            // possible destructor); a boxed non-class `HeapOwned` is not a
            // representable payload, so only `HeapOwned<User>` qualifies.
            HirType::HeapOwned(inner) => {
                if let HirType::User(id) = inner.as_ref() {
                    EnumPayloadDrop::Object(*id)
                } else {
                    EnumPayloadDrop::None
                }
            }
            // A `Shared<T>` / `Weak<T>` payload owns a refcount edge the enum's
            // `DropEnumPayload` releases (strong `RefcountDec` / `WeakDec`); the
            // matching construct-time inc is raised by `refcount_balance`.
            HirType::HeapShared(_) => EnumPayloadDrop::SharedDec,
            HirType::HeapWeak(_) => EnumPayloadDrop::WeakDec,
            // A dynamic `T[]` payload owns its heap buffer (and, for an owning
            // element type, its per-slot resources); the enum's `DropEnumPayload`
            // frees it from the raw union pointer. A static `T[N]` is inline and
            // owns nothing here.
            HirType::Array { size, .. } => match size {
                ArraySize::Dynamic => EnumPayloadDrop::DynArray,
                ArraySize::Static(_) => EnumPayloadDrop::None,
            },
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
            | HirType::Borrow(_)
            | HirType::Ptr(_)
            | HirType::Tuple(_)
            | HirType::Function(_)
            | HirType::Future(_)
            | HirType::Nullable(_)
            | HirType::Range(_)
            | HirType::Vec { .. }
            | HirType::User(_)
            | HirType::TraitObject { .. }
            | HirType::TypeParam(_)
            | HirType::Error => EnumPayloadDrop::None,
        }
    }

    /// `true` when `self` lowers to an LLVM pointer Axle's ownership
    /// rules prove is never null. The five owning / borrowing pointer
    /// wrappers qualify; `Nullable<T>` and non-pointer primitives do
    /// not. Single source of truth for the `nonnull` LLVM attribute
    /// (parameters) and the `!nonnull` load-instruction metadata.
    pub fn is_nonnull_pointer(&self) -> bool {
        match self {
            HirType::HeapOwned(_)
            | HirType::HeapShared(_)
            | HirType::HeapWeak(_)
            | HirType::Borrow(_)
            | HirType::ArenaRef(..) => true,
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
            | HirType::String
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

    /// A `ptr<T>` — the one pointer whose pointee type is a *reading* of the
    /// bytes rather than a claim about them.
    ///
    /// Every other pointer-shaped type names what it points at and cannot be
    /// re-pointed at another pointee without going through this one. That
    /// makes this the type an access may not promise anything about: the
    /// alias metadata reads it (`axle_codegen`'s `!tbaa`), and a promise
    /// stamped on a reinterpreting access is a store the optimiser may drop.
    pub fn is_raw_pointer(&self) -> bool {
        matches!(self, HirType::Ptr(_))
    }

    /// `true` for any of the memory-aware pointer variants.
    ///
    /// Includes `HeapWeak` (a weak reference *is* a non-null pointer for
    /// indexing / `nonnull` purposes). The `free()` gate does **not**
    /// route through here — see [`is_freeable`](Self::is_freeable), which
    /// excludes `HeapWeak` because a weak view must never be freed.
    ///
    /// Enumerated (no `matches!`) so a new pointer variant breaks
    /// compilation here and is classified explicitly.
    pub fn is_pointer_like(&self) -> bool {
        match self {
            HirType::ArenaRef(..)
            | HirType::HeapOwned(_)
            | HirType::HeapShared(_)
            | HirType::HeapWeak(_)
            | HirType::Borrow(_) => true,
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
            | HirType::String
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

    /// `true` when a value of this type is a reference a borrow of it would
    /// share — the shape E0513 keeps from escaping its owner, and the one
    /// `param_ref_attrs` may stamp `nocapture` on. Primitives, `string`,
    /// `TypeParam`, raw `ptr<T>` (already `unsafe`-gated), tuples, ranges and
    /// SIMD vectors are passed by value.
    ///
    /// Two exclusions are deliberate, spelled here so they are not "fixed"
    /// into the gate:
    /// - **`Array` (`T[]`)** — a dynamic array is a pointer, but an array
    ///   parameter is not modelled as a second-class borrow: the stdlib
    ///   forwards and stores array parameters as an ownership transfer
    ///   (`ByteArrayInputStream.constructor(data : i8[])` stores `data`), and
    ///   array lifetime is governed by the tier / owned-field model.
    /// - **`Function` / `Future`** — an escaping closure or handle is
    ///   governed by capture ownership and the concurrency handle model.
    pub fn is_escapable_ref(&self) -> bool {
        match self {
            HirType::HeapOwned(_)
            | HirType::HeapShared(_)
            | HirType::HeapWeak(_)
            | HirType::Borrow(_)
            | HirType::ArenaRef(_, _)
            | HirType::User(_)
            | HirType::TraitObject { .. } => true,
            // A nullable reference is still a reference once non-null.
            HirType::Nullable(inner) => inner.is_escapable_ref(),
            HirType::Array { .. }
            | HirType::Function(_)
            | HirType::Future(_)
            | HirType::Tuple(_)
            | HirType::Range(_)
            | HirType::Vec { .. }
            | HirType::Ptr(_)
            | HirType::TypeParam(_)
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
            | HirType::Error => false,
        }
    }

    /// `true` for a binding whose scope-exit teardown is a *strong*
    /// reference-count decrement: a strict `HeapShared<T>` and a
    /// `Nullable<HeapShared<T>>` (the value `Weak.upgrade` recovers).
    /// Both share one runtime path — the `RefcountInc` / `RefcountDec`
    /// nodes lower to the null-safe `axle_refcount_{increment,decrement}`
    /// calls — so the `Nullable` form balances with the same inc/dec as
    /// the strict one.
    ///
    /// Single source of truth for the strong-refcount taxonomy: the
    /// `refcount_balance` pass increments exactly this set at every alias
    /// site and `drop_insertion` decrements exactly this set at scope
    /// exit, so the two can never drift (a drift would leak or
    /// double-free). `HeapWeak<T>` is deliberately **excluded** — it is
    /// released with a `WeakDec` that has no `WeakInc` counterpart, so its
    /// alias-balancing is a slot collapse owned by `drop_insertion`, not a
    /// per-alias strong inc.
    pub fn is_strong_refcounted(&self) -> bool {
        match self {
            HirType::HeapShared(_) => true,
            // A `Nullable<HeapShared<T>>` shares the strong-refcount path;
            // any other nullable inner does not.
            HirType::Nullable(inner) => matches!(inner.as_ref(), HirType::HeapShared(_)),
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
            | HirType::String
            | HirType::ArenaRef(..)
            | HirType::HeapOwned(_)
            | HirType::HeapWeak(_)
            | HirType::Borrow(_)
            | HirType::Ptr(_)
            | HirType::Array { .. }
            | HirType::Tuple(_)
            | HirType::Function(_)
            | HirType::Future(_)
            | HirType::Range(_)
            | HirType::Vec { .. }
            | HirType::User(_)
            | HirType::TraitObject { .. }
            | HirType::TypeParam(_)
            | HirType::Error => false,
        }
    }

    /// `true` for the scalar value primitives that, wrapped in `T | null`,
    /// need the tagged `{ i1, T }` representation: their value space has no
    /// spare null sentinel (every bit pattern, `0` included, is valid), so
    /// a present flag must ride alongside the payload. Pointer-shaped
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
    /// answers the primitive half they both start from.
    ///
    /// Defined via [`is_numeric`](Self::is_numeric) so a future numeric
    /// scalar is classified at that single enumerated site.
    pub fn is_tagged_nullable_inner(&self) -> bool {
        self.is_value_primitive()
    }

    /// `true` for an array of either kind — inline `T[N]` or heap `T[]`.
    ///
    /// The two halves are [`is_static_array`](Self::is_static_array) and
    /// [`is_dynamic_array`](Self::is_dynamic_array); ask this one where
    /// the storage does not matter, such as recognising an indexable
    /// operand.
    pub fn is_array(&self) -> bool {
        matches!(self, HirType::Array { .. })
    }

    /// `true` for the `Future<T>` handle. A `Thread` is a concurrency handle
    /// too but is a class, not this wrapper: it is a `HirType::User`, and the
    /// consumers of this predicate are asking about the wrapper.
    ///
    /// A `Future<T>` is an `i64` in the handle space: copied like a scalar,
    /// consumed once (`await`), and owning nothing the type itself has to
    /// release.
    pub fn is_future_handle(&self) -> bool {
        matches!(self, HirType::Future(_))
    }

    /// `true` for a buffer whose elements are scalars — it carries no pointer to
    /// anything, so what it holds can name no other allocation.
    pub fn is_scalar_buffer(&self) -> bool {
        match self {
            HirType::Array {
                elem,
                size: ArraySize::Dynamic,
            }
            | HirType::HeapOwned(elem) => elem.is_value_primitive(),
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
            | HirType::String
            | HirType::ArenaRef(..)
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

    /// `true` for types a user `free(...)` may release: the owning /
    /// borrowing / arena pointer variants, `Array<T>` (lowered as
    /// `malloc<T>(n)`), and the raw `ptr` type (libc bindings).
    ///
    /// `HeapWeak<T>` is deliberately excluded — and this is why the set
    /// is enumerated here rather than delegating to [`is_pointer_like`],
    /// which *does* include it. A weak reference does not own the block:
    /// it aliases a `HeapShared` allocation whose lifetime is governed by
    /// the strong refcount (released by `axle_shared_free` when the
    /// strong count reaches zero), and its own scope-exit drop is a weak
    /// release (`axle_weak_decrement`). Letting `free(weak)` through the
    /// gate would request a manual free on a non-owning view — a
    /// double-free / decrement-imbalance hazard the `HeapWeak` /
    /// `HeapShared` split exists precisely to forbid.
    ///
    /// `String` is also excluded: it owns its buffer through the
    /// `AxleString` ABI and is freed by `axle_string_free` at scope
    /// exit, not by user `free(...)`.
    ///
    /// Enumerated (no wildcard) so a future pointer variant must be
    /// classified here explicitly rather than silently inheriting a
    /// freeable / non-freeable verdict.
    pub fn is_freeable(&self) -> bool {
        match self {
            HirType::HeapOwned(_)
            | HirType::Borrow(_)
            | HirType::ArenaRef(..)
            | HirType::Array { .. }
            | HirType::Ptr(_) => true,
            // A refcounted block is released by `axle_shared_free` at zero, never
            // by `libc::free` — a manual `free` asks for a release of a block the
            // value does not own. `HeapWeak` was excluded for the same reason.
            HirType::HeapShared(_)
            | HirType::HeapWeak(_)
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

    /// `true` for a dynamic array (`T[]`) — a heap buffer with a
    /// runtime length, carrying the `[ capacity | length ]` header.
    /// Distinct from a static `T[N]` (inline, no header). Read where
    /// codegen must single out the header-bearing buffers: the
    /// header-base recovery on `free`, the runtime bounds guard.
    /// `true` when a binding of this type **names heap storage** somebody has
    /// to release: an owned object, a string, or a dynamic array's buffer.
    ///
    /// Read through `Nullable`, since a nullable owner still owns what it
    /// holds. A borrow and an arena reference own nothing by construction; a
    /// share is balanced rather than released once, so its discipline is
    /// refcounting and not a release; a static `T[N]` and every scalar are
    /// the frame's. Whether a *particular binding's* dynamic array was
    /// promoted to inline storage is a stamp on the binding, not a property
    /// of the type — [`crate::HirLocal::owns_heap_storage`] is the answer
    /// that folds the two.
    pub fn names_heap_storage(&self) -> bool {
        match self {
            HirType::Nullable(inner) => inner.names_heap_storage(),
            HirType::HeapOwned(_) | HirType::String => true,
            HirType::Array { .. } => self.is_dynamic_array(),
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
            | HirType::HeapShared(_)
            | HirType::HeapWeak(_)
            | HirType::Borrow(_)
            | HirType::Ptr(_)
            | HirType::Tuple(_)
            | HirType::Function(_)
            | HirType::Future(_)
            | HirType::Range(_)
            | HirType::Vec { .. }
            | HirType::User(_)
            | HirType::TraitObject { .. }
            | HirType::TypeParam(_)
            | HirType::Error => false,
        }
    }

    pub fn is_dynamic_array(&self) -> bool {
        match self {
            HirType::Array { size, .. } => {
                matches!(size, ArraySize::Dynamic)
            }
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
            | HirType::String
            | HirType::ArenaRef(..)
            | HirType::HeapOwned(_)
            | HirType::HeapShared(_)
            | HirType::HeapWeak(_)
            | HirType::Borrow(_)
            | HirType::Ptr(_)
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

    /// `true` when a binding of this type keeps its **buffer address in
    /// its own storage slot**, so an indexing GEP must load the slot
    /// first and walk the loaded pointer.
    ///
    /// The distinction is not cosmetic: for an inline `T[N]` the alloca
    /// *is* the buffer, while for every type here the alloca holds a
    /// pointer *to* it. GEPing the slot directly in the second case
    /// walks the stack-resident pointer instead of the buffer, and the
    /// corruption only shows once an index ≥ 1 is written.
    ///
    /// Deliberately wider than [`is_pointer_like`](Self::is_pointer_like),
    /// which answers a different question — whether the value is an
    /// owning/borrowing reference for refcount and null purposes, and
    /// which a raw `ptr<T>` is not. Storage layout and ownership are
    /// separate facts; one predicate cannot carry both.
    pub fn slot_holds_buffer_pointer(&self) -> bool {
        self.is_pointer_like() || self.is_dynamic_array() || matches!(self, HirType::Ptr(Some(_)))
    }

    /// `true` for a static array (`T[N]`) — a fixed-size buffer that
    /// sits inline in its parent storage with no runtime length header.
    /// Twin of [`is_dynamic_array`](Self::is_dynamic_array): read where
    /// codegen must single out the inline buffers that use a typed
    /// `[N x T]` GEP shape and cross the ABI as an opaque pointer (a
    /// static array param), as opposed to the header-bearing dynamic
    /// `T[]`.
    pub fn is_static_array(&self) -> bool {
        match self {
            HirType::Array { size, .. } => {
                matches!(size, ArraySize::Static(_))
            }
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
            | HirType::String
            | HirType::ArenaRef(..)
            | HirType::HeapOwned(_)
            | HirType::HeapShared(_)
            | HirType::HeapWeak(_)
            | HirType::Borrow(_)
            | HirType::Ptr(_)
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

    /// The compile-time element count of a static array (`T[N]`), or
    /// `None` for a dynamic array / non-array. Lets codegen read the
    /// guard length without re-matching the `Array { Static(n) }` shape.
    pub fn static_array_len(&self) -> Option<u64> {
        // `if let` rather than a `match … { _ => None }`: this crate
        // denies `clippy::wildcard_enum_match_arm`, so a wildcard arm
        // over `HirType` fails the lint. The single-pattern `if let`
        // extracts the `Static(n)` payload without a wildcard.
        if let HirType::Array {
            size: ArraySize::Static(n),
            ..
        } = self
        {
            Some(*n)
        } else {
            None
        }
    }

    /// `true` for HIR types whose runtime representation is a single
    /// SSA value at the LLVM level — scalars (integers, floats, bool,
    /// char, unit), `String`, the pointer-like wrappers
    /// (`HeapOwned<T>`, `HeapShared<T>`, `Borrow<T>`, `ArenaRef<T>`),
    /// and `Nullable<T>`. Aggregate shapes (`Array`, user `struct` /
    /// `class` by value, `Tuple`, `Range`) require an alloca for
    /// addressable storage and do not fit.
    ///
    /// Used by sema's `slot_class` analysis to decide between
    /// `SlotClass::Direct` and `SlotClass::Alloca`.
    pub fn fits_in_ssa_value(&self) -> bool {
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
            | HirType::Error
            | HirType::String
            | HirType::HeapOwned(_)
            | HirType::HeapShared(_)
            | HirType::HeapWeak(_)
            | HirType::Borrow(_)
            | HirType::ArenaRef(..)
            | HirType::Nullable(_)
            | HirType::Ptr(_) => true,
            HirType::Array { .. }
            | HirType::Tuple(_)
            | HirType::Function(_)
            | HirType::Future(_)
            | HirType::Range(_)
            | HirType::Vec { .. }
            | HirType::User(_)
            | HirType::TraitObject { .. }
            | HirType::TypeParam(_) => false,
        }
    }

    /// `true` when a value of this type rides the uniform `i64` **handle
    /// slot** the concurrency thunk widens into and `await` narrows back
    /// out of — the round-trip set `spawn` / `await` rest on.
    ///
    /// Single source of truth for that set: sema's `hir_checks::async_check`
    /// raises E0729 off it and codegen projects it onto its widen / narrow
    /// arms. A type admitted here with no codegen arm is a program the gate
    /// cleared and codegen refused with an internal error. Each refused shape
    /// has no defined `i64` transport.
    ///
    /// Not [`fits_in_ssa_value`](Self::fits_in_ssa_value): a `Nullable` fits a
    /// register yet no handle carries it, while an `Array` rides a handle yet
    /// needs an alloca.
    pub fn is_handle_portable(&self) -> bool {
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
            | HirType::String
            | HirType::HeapOwned(_)
            | HirType::HeapShared(_)
            | HirType::HeapWeak(_)
            | HirType::ArenaRef(..)
            | HirType::Borrow(_)
            | HirType::Ptr(_)
            | HirType::Tuple(_)
            | HirType::Array { .. }
            | HirType::User(_)
            | HirType::TraitObject { .. } => true,
            HirType::Vec { .. }
            | HirType::Function(_)
            | HirType::Range(_)
            | HirType::Nullable(_)
            | HirType::Future(_)
            | HirType::TypeParam(_)
            | HirType::Error => false,
        }
    }

    /// The alignment, in bytes, of the address a loaded value of this type
    /// holds — what `!align` may state on that load — or `None` when the
    /// type's pointers promise nothing beyond their pointee's own alignment.
    ///
    /// The alignment is a [`ProvenAlign`], the same carrier a raw access uses
    /// for the alignment sema proved for its address: the value is a power of
    /// two bounded by the allocation alignment, and a bare `u32` would admit
    /// widths no allocator guarantees.
    ///
    /// `!align` is a claim about the address the loaded pointer *holds*, not
    /// about the slot it was read from. Only a `Shared` handle earns it: the
    /// payload follows a header in a block the shared allocator aligns to
    /// `axle_common::limits::ALLOCATION_ALIGN`, so the handle is a multiple of it
    /// whatever the payload type asks for. Every other pointer kind can address
    /// storage placed at its own ABI alignment only: an arena object is
    /// bump-placed at its class alignment, an inlined child sits at an offset
    /// inside its parent, a stack object is an alloca, and a string handle may
    /// address a literal or a foreign buffer.
    ///
    /// A `T | null` over a pointer inherits the inner decision (null satisfies
    /// any alignment); over a value it is a tagged aggregate, on which the
    /// verifier rejects `!align`.
    pub fn loaded_pointer_alignment(&self) -> Option<ProvenAlign> {
        match self {
            HirType::HeapShared(_) => Some(ProvenAlign::Sixteen),
            HirType::Nullable(inner) if !inner.is_tagged_nullable_inner() => {
                inner.loaded_pointer_alignment()
            }
            HirType::Nullable(_)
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
            | HirType::HeapOwned(_)
            | HirType::HeapWeak(_)
            | HirType::ArenaRef(..)
            | HirType::Borrow(_)
            | HirType::Ptr(_)
            | HirType::Tuple(_)
            | HirType::Array { .. }
            | HirType::User(_)
            | HirType::TraitObject { .. }
            | HirType::Vec { .. }
            | HirType::Function(_)
            | HirType::Range(_)
            | HirType::Future(_)
            | HirType::TypeParam(_)
            | HirType::Error => None,
        }
    }
}

/// Recursive questions about what a type *contains* — the ones a walk
/// over the type tree answers, rather than a look at its outermost
/// constructor.
impl HirType {
    /// `true` when a `Weak<T>` appears anywhere in this type.
    ///
    /// A weak reference is a non-owning view, so a pass that has to know
    /// whether a value participates in the weak/strong protocol has to
    /// look through every wrapper, element and field type to find one.
    pub fn mentions_weak(&self) -> bool {
        if matches!(self, HirType::HeapWeak(_)) {
            return true;
        }
        self.contained_types().iter().any(|t| t.mentions_weak())
    }

    /// `true` when a type parameter appears anywhere in this type — the
    /// question that separates a generic template from an instantiation.
    pub fn contains_type_param(&self) -> bool {
        if matches!(self, HirType::TypeParam(_)) {
            return true;
        }
        self.contained_types()
            .iter()
            .any(|t| t.contains_type_param())
    }

    /// The types this one is built out of, one level down.
    ///
    /// A `User(id)` is **not** expanded: its fields live in the program,
    /// not in the type, and a walker that needs them says so by asking
    /// the program. Enumerated with no wildcard, so a new variant has to
    /// declare what it contains before a recursive question can silently
    /// stop descending into it.
    pub fn contained_types(&self) -> Vec<&HirType> {
        match self {
            HirType::HeapOwned(inner)
            | HirType::HeapShared(inner)
            | HirType::HeapWeak(inner)
            | HirType::Borrow(inner)
            | HirType::ArenaRef(inner, _)
            | HirType::Nullable(inner)
            | HirType::Array { elem: inner, .. }
            | HirType::Range(inner)
            | HirType::Future(inner)
            | HirType::Vec { elem: inner, .. } => vec![inner],
            HirType::Ptr(inner) => inner.iter().map(|b| b.as_ref()).collect(),
            HirType::Tuple(parts) => parts.iter().collect(),
            // The arguments live in the type, so a walk must descend into them:
            // `Source<T>` in a contract names a type parameter.
            HirType::TraitObject { args, .. } => args.iter().collect(),
            HirType::Function(sig) => sig
                .params
                .iter()
                .chain(iter::once(sig.return_type.as_ref()))
                .collect(),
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
            | HirType::String
            | HirType::Unit
            | HirType::User(_)
            | HirType::TypeParam(_)
            | HirType::Error => Vec::new(),
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn test_scalar_signedness_unsigned_types_are_unsigned() {
        for ty in [HirType::U8, HirType::U16, HirType::U32, HirType::U64] {
            assert_eq!(ty.scalar_signedness(), ScalarSignedness::Unsigned);
            assert!(ty.is_integer());
        }
        for ty in [HirType::I8, HirType::I16, HirType::I32, HirType::I64] {
            assert_eq!(ty.scalar_signedness(), ScalarSignedness::Signed);
        }
    }

    #[test]
    fn test_scalar_signedness_non_integers_default_to_signed() {
        // The inert default. `Bool` in particular must stay `Signed` here
        // even though `i1` zero-extends — the extension is decided by the
        // width, and claiming `Unsigned` would say something false about a
        // type that has no arithmetic signedness at all.
        for ty in [
            HirType::Bool,
            HirType::Char,
            HirType::F32,
            HirType::F64,
            HirType::String,
            HirType::Unit,
        ] {
            assert_eq!(ty.scalar_signedness(), ScalarSignedness::Signed);
            assert!(!ty.is_integer());
        }
    }

    /// A vector's signedness is its lane's. The stamp a vector `>>` reads comes
    /// from here, so an unsigned lane answering the inert `Signed` default
    /// would lower `u32x8 >> n` to `ashr`.
    #[test]
    fn test_scalar_signedness_vector_answers_for_its_lane() {
        let lanes = |elem: HirType| HirType::Vec {
            elem: Box::new(elem),
            lanes: 8,
        };
        assert_eq!(
            lanes(HirType::U32).scalar_signedness(),
            ScalarSignedness::Unsigned
        );
        assert_eq!(
            lanes(HirType::I32).scalar_signedness(),
            ScalarSignedness::Signed
        );
        assert_eq!(
            lanes(HirType::F32).scalar_signedness(),
            ScalarSignedness::Signed
        );
    }

    #[test]
    fn test_int_kind_pairs_each_unsigned_width_with_its_signed_twin() {
        // Width and signedness come off one answer, so they cannot drift:
        // flipping the sign of `uN`'s kind must land exactly on `iN`'s.
        for (signed, unsigned) in [
            (HirType::I8, HirType::U8),
            (HirType::I16, HirType::U16),
            (HirType::I32, HirType::U32),
            (HirType::I64, HirType::U64),
        ] {
            let (s, u) = (signed.int_kind(), unsigned.int_kind());
            assert_eq!(s.map(|k| k.bits()), u.map(|k| k.bits()));
            assert_eq!(s.map(IntKind::flip_sign), u);
            assert_eq!(signed.int_bit_width(), unsigned.int_bit_width());
            assert_eq!(signed.storage_size_bytes(), unsigned.storage_size_bytes());
        }
    }

    #[test]
    fn test_mono_dimension_unsigned_has_its_own_slot_not_the_signed_one() {
        // The dimension keys which instantiated body a generic call reaches,
        // so `u32` sharing `"i32"` would hand `ArrayList<u32>` the body
        // compiled to compare, divide and print its elements as signed —
        // sorting four billion below one.
        for ty in [HirType::U8, HirType::U16, HirType::U32] {
            assert_eq!(ty.mono_dimension(), Some("u32"));
        }
        assert_eq!(HirType::U64.mono_dimension(), Some("u64"));

        for (signed, unsigned) in [
            (HirType::I8, HirType::U8),
            (HirType::I16, HirType::U16),
            (HirType::I32, HirType::U32),
            (HirType::I64, HirType::U64),
        ] {
            assert_ne!(
                signed.mono_dimension(),
                unsigned.mono_dimension(),
                "{signed:?} and {unsigned:?} must not share an instantiation"
            );
        }
    }

    use super::*;
    use crate::ids::ArenaId;
    use crate::ty::ArraySize;

    /// `Char` is a 32-bit codepoint that is **not** an arithmetic
    /// integer, and the pointer / vector wrappers are never integers.
    /// These are the dangerous frontiers of the "signed integers only"
    /// invariant: a future "simplification" folding `Char` into
    /// `is_integer` would not break any other `ty/` test, only surface
    /// far downstream (const-fold out of range, `Char→I64` widening
    /// wrongly accepted). This test locks the boundary.
    #[test]
    fn is_integer_rejects_char_pointers_and_vectors() {
        assert!(HirType::I32.is_integer());
        assert!(!HirType::Char.is_integer());
        assert!(!HirType::Bool.is_integer());
        assert!(!HirType::HeapOwned(Box::new(HirType::I32)).is_integer());
        assert!(!HirType::Ptr(Some(Box::new(HirType::I8))).is_integer());
        assert!(!HirType::Vec {
            elem: Box::new(HirType::I32),
            lanes: 4,
        }
        .is_integer());
    }

    /// `is_tagged_nullable_inner` decides the `T | null` representation:
    /// a non-pointer scalar (`0` is a valid value, no spare null
    /// sentinel) needs the tagged `{ i1, T }` struct, while every
    /// pointer-shaped inner — and `Unit`, the bare `null` literal's
    /// floor — keeps the opaque-pointer (null = null pointer) form.
    #[test]
    fn is_tagged_nullable_inner_only_value_primitives() {
        for t in [
            HirType::I8,
            HirType::I16,
            HirType::I32,
            HirType::I64,
            HirType::F32,
            HirType::F64,
            HirType::Bool,
            HirType::Char,
        ] {
            assert!(t.is_tagged_nullable_inner(), "{t:?} must be tagged");
        }
        for t in [
            HirType::Unit,
            HirType::String,
            HirType::HeapOwned(Box::new(HirType::I32)),
            HirType::HeapShared(Box::new(HirType::I32)),
            HirType::Borrow(Box::new(HirType::I32)),
            HirType::Nullable(Box::new(HirType::I32)),
            HirType::User(TypeId::new(1)),
        ] {
            assert!(!t.is_tagged_nullable_inner(), "{t:?} must NOT be tagged");
        }
    }

    /// `is_freeable` gates the user `free(...)` statement, and **neither half
    /// of a refcounted pair passes it**.
    ///
    /// The block is released by `axle_shared_free` when the strong count
    /// reaches zero. `libc::free` on it — through the strong handle or the weak
    /// view — returns a block the value does not own and leaves the count and
    /// the `{strong, weak}` header behind. Both are pointer-like, which is
    /// exactly why the test says so: pointer-like is the property that makes the
    /// strong half look freeable while the weak one is excluded.
    ///
    /// This is the type-model half of the gate; the two `compile_fail` samples
    /// (`free_of_a_shared_rejected`, `s08_free_weak_rejected`) are the
    /// end-to-end half.
    #[test]
    fn is_freeable_excludes_both_halves_of_a_refcounted_pair() {
        let owned = HirType::HeapOwned(Box::new(HirType::I32));
        let shared = HirType::HeapShared(Box::new(HirType::I32));
        let weak = HirType::HeapWeak(Box::new(HirType::I32));
        // An owning pointer is the shape `free` exists for.
        assert!(owned.is_freeable());
        // Both refcounted shapes are pointer-like and neither is freeable.
        assert!(shared.is_pointer_like());
        assert!(!shared.is_freeable());
        assert!(weak.is_pointer_like());
        assert!(!weak.is_freeable());
    }

    /// The E0729 gate and codegen's `abi64_encoding_of` both read this
    /// predicate; the corpus exercises the admitted half end to end, so the
    /// refusal half is the one pinned here.
    #[test]
    fn test_loaded_pointer_alignment_only_a_shared_handle_states_one() {
        let shared = HirType::HeapShared(Box::new(HirType::I32));
        assert_eq!(
            shared.loaded_pointer_alignment(),
            Some(ProvenAlign::Sixteen)
        );
        assert_eq!(
            HirType::Nullable(Box::new(shared)).loaded_pointer_alignment(),
            Some(ProvenAlign::Sixteen),
            "null satisfies any alignment, so a nullable handle inherits it"
        );
        assert_eq!(
            HirType::HeapOwned(Box::new(HirType::I32)).loaded_pointer_alignment(),
            None
        );
        assert_eq!(
            HirType::Nullable(Box::new(HirType::I32)).loaded_pointer_alignment(),
            None,
            "a nullable value is a tagged aggregate"
        );
    }

    #[test]
    fn is_handle_portable_admits_the_round_trip_set_and_refuses_the_rest() {
        for ty in [
            HirType::I64,
            HirType::U8,
            HirType::F64,
            HirType::Bool,
            HirType::Char,
            HirType::Unit,
            HirType::String,
            HirType::Ptr(None),
            HirType::HeapOwned(Box::new(HirType::I32)),
            HirType::HeapShared(Box::new(HirType::I32)),
            HirType::HeapWeak(Box::new(HirType::I32)),
            HirType::ArenaRef(Box::new(HirType::I32), ArenaId::new(0)),
            HirType::Borrow(Box::new(HirType::I32)),
            HirType::Tuple(vec![HirType::I32].into()),
            HirType::Array {
                elem: Box::new(HirType::I32),
                size: ArraySize::Dynamic,
            },
            HirType::User(TypeId::new(1)),
        ] {
            assert!(ty.is_handle_portable(), "{ty:?} must cross the handle slot");
        }
        // `Nullable` and `Error` fit one register, yet have no `i64` transport.
        for ty in [
            HirType::Vec {
                elem: Box::new(HirType::F32),
                lanes: 4,
            },
            HirType::Range(Box::new(HirType::I32)),
            HirType::Nullable(Box::new(HirType::I32)),
            HirType::Future(Box::new(HirType::I32)),
            HirType::TypeParam(0),
            HirType::Error,
        ] {
            assert!(!ty.is_handle_portable(), "{ty:?} must NOT be portable");
        }
    }

    #[test]
    fn is_freeable_covers_arrays_arena_and_raw_ptr() {
        let arr = HirType::Array {
            elem: Box::new(HirType::I32),
            size: ArraySize::Dynamic,
        };
        let arena = HirType::ArenaRef(Box::new(HirType::I32), ArenaId::new(0));
        assert!(arr.is_freeable());
        assert!(arena.is_freeable());
        assert!(HirType::Borrow(Box::new(HirType::I32)).is_freeable());
        assert!(HirType::Ptr(None).is_freeable());
        // String owns its buffer through the AxleString ABI — not user-freeable.
        assert!(!HirType::String.is_freeable());
        // A plain scalar is not freeable.
        assert!(!HirType::I32.is_freeable());
    }

    /// `enum_payload_owns_resource` is the single predicate the enum
    /// declaration gate, the drop-insertion owning-enum collector, and the
    /// codegen `drop_enum` variant collector all read. It must answer `true`
    /// for exactly the payload fields a `DropEnumPayload` can free — `string`,
    /// an owning object `HeapOwned<User>`, a `Shared<T>` / `Weak<T>` reference,
    /// and a dynamic `T[]` buffer — and `false` for scalars (own nothing), a
    /// static `T[N]` (inline), and a boxed non-class `HeapOwned`.
    #[test]
    fn enum_payload_drop_names_the_release_mechanism_for_each_owning_shape() {
        // The half a bare predicate cannot express, and the half codegen must
        // not re-derive: *which* teardown each owning payload gets. A wrong shape
        // here is a wrong free — a leak, a double-free, or a dtor that never
        // runs — so each is pinned rather than only "owns something".
        let class = TypeId::new(3);
        assert_eq!(
            HirType::String.enum_payload_drop(),
            EnumPayloadDrop::StringFree
        );
        assert_eq!(
            HirType::HeapOwned(Box::new(HirType::User(class))).enum_payload_drop(),
            EnumPayloadDrop::Object(class),
            "the class travels with the shape so the emit site resolves the dtor without re-peeling"
        );
        assert_eq!(
            HirType::HeapShared(Box::new(HirType::User(class))).enum_payload_drop(),
            EnumPayloadDrop::SharedDec
        );
        assert_eq!(
            HirType::HeapWeak(Box::new(HirType::User(class))).enum_payload_drop(),
            EnumPayloadDrop::WeakDec,
            "a weak payload releases the weak count only — never a strong dtor/free"
        );
        assert_eq!(
            HirType::Array {
                elem: Box::new(HirType::I32),
                size: ArraySize::Dynamic,
            }
            .enum_payload_drop(),
            EnumPayloadDrop::DynArray
        );
        // A boxed non-class `HeapOwned` is not a representable object payload:
        // it must classify as owning *nothing*, not as an `Object` with no class.
        assert_eq!(
            HirType::HeapOwned(Box::new(HirType::I32)).enum_payload_drop(),
            EnumPayloadDrop::None
        );
        assert_eq!(
            HirType::Array {
                elem: Box::new(HirType::I32),
                size: ArraySize::Static(4),
            }
            .enum_payload_drop(),
            EnumPayloadDrop::None,
            "a static T[N] is inline — no allocation to release"
        );
    }

    #[test]
    fn enum_payload_owns_resource_string_object_shared_weak_and_dynamic_array() {
        let owned_obj = HirType::HeapOwned(Box::new(HirType::User(TypeId::new(3))));
        assert!(HirType::String.enum_payload_owns_resource());
        assert!(owned_obj.enum_payload_owns_resource());
        // Scalars own nothing.
        assert!(!HirType::I32.enum_payload_owns_resource());
        assert!(!HirType::Bool.enum_payload_owns_resource());
        // A boxed non-class `HeapOwned` is not a representable object payload.
        assert!(!HirType::HeapOwned(Box::new(HirType::I32)).enum_payload_owns_resource());
        // Refcounted references own a strong / weak edge the drop path releases.
        assert!(HirType::HeapShared(Box::new(HirType::User(TypeId::new(3))))
            .enum_payload_owns_resource());
        assert!(
            HirType::HeapWeak(Box::new(HirType::User(TypeId::new(3)))).enum_payload_owns_resource()
        );
        // A dynamic `T[]` owns its heap buffer.
        assert!(HirType::Array {
            elem: Box::new(HirType::I32),
            size: ArraySize::Dynamic,
        }
        .enum_payload_owns_resource());
        // A static `T[N]` is inline — no allocation, owns nothing here.
        assert!(!HirType::Array {
            elem: Box::new(HirType::I32),
            size: ArraySize::Static(4),
        }
        .enum_payload_owns_resource());
    }

    #[test]
    fn pointer_like_classification() {
        let arena = HirType::ArenaRef(Box::new(HirType::I32), ArenaId::new(0));
        assert!(arena.is_pointer_like());
        assert!(HirType::HeapWeak(Box::new(HirType::I32)).is_pointer_like());
        assert!(!HirType::I32.is_pointer_like());
        assert!(!HirType::Ptr(None).is_pointer_like());
    }
}

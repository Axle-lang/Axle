//! [`HirType`] — the fully-resolved type representation used by the
//! HIR.
//!
//! Unlike `axle_ast::AxleType`, [`HirType`]:
//!
//! - Has **no `Inferred` variant** — by the time sema produces HIR,
//!   every expression carries a concrete type.
//! - Has a dedicated [`HirType::Error`] variant — distinct from
//!   `Unit` so `Unit` means real `void` return and `Error` signals
//!   "sema emitted a diagnostic; don't cascade further type errors
//!   from this subtree".
//! - Gives **memory-aware pointer variants** (`ArenaRef`, `HeapOwned`,
//!   `HeapShared`, `Borrow`) rather than a single ambiguous
//!   `Pointer(Box<AxleType>)`.
//! - References user-defined types by [`TypeId`] (interned key), not
//!   by string name.
//!
//! Internal split:
//! - this file: enum + struct definitions + tests.
//! - `classify`: boolean type predicates (`is_integer`, `is_float`,
//!   `is_pointer_like`, `is_freeable`, …).
//! - `dimension`: ABI mono-dimension, storage size and layout
//!   classification (`mono_dimension`, `storage_size_bytes`,
//!   `int_bit_width`, `array_element`, `peel_ownership`).
//! - `bounded`: the window a bounded integer slot declares, and the peel that
//!   gives an expression its base type.
//! - `peel`: wrapper-peeling helpers (`peel_nullable`, `peel_class_id`,
//!   `peel_to_addressable_root`) — all *shape* questions.
//! - `element_peel`: what a pointer points at, what an array holds and what a
//!   range or iterable yields (`peel_pointer`, `peel_array`).
//! - `conversion`: the numeric conversion matrix, whether every value of one
//!   numeric type survives in another.
//! - `indexable`: `peel_indexable`, the element type `v[i]` reads — the one
//!   peeler that refuses a wrapper (`Shared<T[]>`) for an address reason.
//! - `ownership`: what a type says about who may release what it names,
//!   which is a different answer for the same type and is kept apart for
//!   exactly that reason.
//! - `param_abi`: whether a `User(id)` crosses a parameter boundary by
//!   pointer — the one home for the reference-type / record ABI split.
//! - `element_class`: the program facts an array's per-slot classifier needs
//!   to tell a heap class from an inline value or a stdlib handle.

mod alias;
mod bounded;
mod classify;
mod conversion;
mod dimension;
mod element_class;
mod element_peel;
mod indexable;
mod layout_repr;
mod leaves;
pub mod nullable;
mod ownership;
mod param_abi;
mod peel;
mod reach;
mod render;
mod tier;
mod tuple;
mod user_id;

pub use alias::AliasClass;
pub use bounded::{BoundedWindow, SlotWindow};
pub use classify::EnumPayloadDrop;
pub use conversion::Conversion;
pub use dimension::{MONO_DIM_F64, MONO_DIM_I32, MONO_DIM_I64, MONO_DIM_STRING};
pub use element_class::{
    is_heap_class, is_owning_enum, is_struct_value, ClassAnswers, ElementClassFacts,
};
pub use layout_repr::{LayoutRepr, RecordPacking};
pub use render::PrintRendering;
pub use tier::Tier;
pub use tuple::{TupleLabels, TupleShape};

use crate::ids::{ArenaId, TypeId};

/// Compile-time array size.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum ArraySize {
    /// Fixed-size array known at compile time.
    Static(u64),
    /// Dynamic-length array (length lives at runtime alongside the ptr).
    Dynamic,
}

/// How a function value is called, and therefore what one *is*.
///
/// The two ABIs are not two conventions over one representation — they are
/// two representations:
///
/// * [`Axle`](Self::Axle) is the fat `{ ptr code, ptr env }`, and its code
///   pointer takes the environment as a **trailing** parameter. That is
///   what lets one indirect-call site invoke a capturing lambda and a bare
///   function through one shape.
/// * [`C`](Self::C) is one machine word holding the function's own
///   address, called with exactly the parameters written. No environment,
///   nowhere to put one — which is why a value of this type can only come
///   from something that captures nothing.
///
/// A `bool` would have been enough for two, and is exactly what makes a
/// third (a 32-bit Win32 `"stdcall"`) a second boolean beside the first
/// instead of an arm every reader has to answer.
#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize,
)]
pub enum FnAbi {
    /// The language's own calling convention and fat representation.
    #[default]
    Axle,
    /// The platform C ABI: one word, no environment.
    C,
}

impl FnAbi {
    /// `true` when a value of this ABI is a bare code address rather than
    /// a `{ code, env }` pair. The single question codegen asks, so the
    /// two representations are told apart in one place.
    pub fn is_thin(self) -> bool {
        matches!(self, Self::C)
    }
}

/// Signature of a function-typed value: parameter types + return type.
///
/// Note: this describes a first-class function value. The declared
/// signature of a top-level function lives on [`crate::HirFunction`]
/// directly.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct FunctionSig {
    pub params: Vec<HirType>,
    pub return_type: Box<HirType>,
    pub is_async: bool,
    pub is_variadic: bool,
    /// Which ABI a value of this type is called through — and therefore
    /// what one *is*.
    ///
    /// `#[serde(default)]` because a signature written before this field
    /// existed is an Axle one; the stdlib metadata blob is read back by a
    /// compiler that may be newer than the one that wrote it.
    #[serde(default)]
    pub abi: FnAbi,
}

/// Fully-resolved HIR type.
///
/// Note: `PartialEq` but not `Eq` — `Function` and `Tuple` carry
/// `Vec<HirType>` so strict `Eq` on floating-point-embedded types
/// would need more care. Callers that key maps on types should
/// intern via [`TypeId`] instead.
#[derive(Debug, Default, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum HirType {
    // === Primitives ===
    I8,
    I16,
    I32,
    I64,
    /// The four unsigned widths. Their whole difference from the signed four
    /// is the *instruction* an operation on them selects — `udiv` over `sdiv`,
    /// `lshr` over `ashr`, `ult` over `slt`, `zext` over `sext` — and that
    /// choice is derived from one place, [`HirType::int_kind`], never from a
    /// variant name spelled out at the use site.
    ///
    /// They do **not** get their own alias class: `u32` and `i32` name the same
    /// four bytes, so a distinct class would let TBAA reorder a store to one
    /// past a load of the other. See `super::alias`.
    U8,
    U16,
    U32,
    U64,
    F32,
    F64,
    Bool,
    /// Unicode codepoint (32 bits).
    Char,
    /// Unit / void — emitted whenever a statement needs an expression.
    /// The `Default` for `HirType` so freshly-constructed
    /// parameters / locals start as `Unit` until sema resolves
    /// their declared type.
    #[default]
    Unit,
    /// Runtime-managed string ({ `ptr<i8>`, i64 length }).
    String,

    // === Memory-aware pointer variants ===
    /// Reference into an arena scope — freed when the arena resets.
    ArenaRef(Box<HirType>, ArenaId),
    /// Owning heap allocation — freed by `drop` / drop.
    HeapOwned(Box<HirType>),
    /// Reference-counted shared heap allocation.
    HeapShared(Box<HirType>),
    /// Weak reference to a `HeapShared` block (`Weak<T>`). Same pointer
    /// representation as `HeapShared` — it aliases the very same block —
    /// but distinguished so its scope-exit drop is a weak release
    /// (`axle_weak_decrement`) rather than a strong refcount decrement,
    /// and so a value of it cannot be dereferenced as `T` without an
    /// `upgrade`. Created by `Shared.downgrade()`; consumed by
    /// `Weak.upgrade()`.
    HeapWeak(Box<HirType>),
    /// Borrowed reference (`&T`) — transient, non-owning.
    Borrow(Box<HirType>),
    /// Raw pointer: opaque (`None`) or element-typed (`Some(T)`).
    /// Lowers to LLVM opaque `ptr` regardless of `T` — the element
    /// type is an Axle-side typing constraint only. Carries no
    /// ownership / lifetime semantics; reading or writing through it
    /// requires an `unsafe { }` block — a constraint enforced sema-side
    /// by the raw-deref check (E0707), not by this type alone (the type
    /// only records that the value *is* a raw pointer). Introduced for
    /// direct libc / libm bindings (`malloc`, `read`, …) — see
    /// `axle/ffi/libc/mem.axle`.
    Ptr(Option<Box<HirType>>),

    // === Composites ===
    Array {
        elem: Box<HirType>,
        size: ArraySize,
    },
    Tuple(TupleShape),
    Function(FunctionSig),

    // === Concurrency ===
    /// A concurrency handle — the single handle type both execution
    /// backings share. It names a claim on a value: `await t` yields the
    /// `T`, whatever backing minted the handle.
    ///
    /// `spawn f(args)` mints one over a stackful task; calling an `async fn`
    /// mints one over a coroutine state machine.
    ///
    /// The runtime door dispatches on the entry's kind, so the handle carries
    /// no backing discriminator.
    Future(Box<HirType>),

    // === Nullable wrapper ===
    Nullable(Box<HirType>),

    // === Range (as produced by `start..end` / `start..=end`) ===
    Range(Box<HirType>),

    // === Bounded integer ===
    /// `i32<0..28>` — an integer slot that declares a window narrower than its
    /// machine kind. Laid out exactly as `base`; the window is a promise the
    /// store into the slot keeps (see `bounded`). It types slots only: an
    /// expression's own type is always the peeled base, which
    /// [`crate::HirExpr::new`] enforces.
    Bounded {
        base: Box<HirType>,
        window: BoundedWindow,
    },

    // === SIMD vector types ===
    /// Fixed-lane SIMD vector — `f32x8`, `i32x4`, `u8x16`, … Lowers to LLVM
    /// `<lanes x elem>`. `elem` is a numeric scalar primitive and carries the
    /// whole of the lane's identity, signedness included: `u8x16` holds
    /// `elem = U8` and `i8x16` holds `elem = I8`, and the operations that
    /// differ between them (`sdiv`/`udiv`, `smax`/`umax`, `ashr`/`lshr`) are
    /// selected from it through [`HirType::scalar_signedness`] — the same
    /// producer every scalar op reads.
    ///
    /// A separate `signed` flag would put one fact in two places inside one
    /// type, free to contradict each other. It did: `u8x16` resolved through
    /// the parser as `elem: U8, signed: true` and through the type-name path
    /// as `elem: I8, signed: false` — two values comparing unequal while
    /// rendering identically, and the diagnostic that fell out of it read
    /// `declared u8x16, initializer is u8x16`.
    Vec {
        elem: Box<HirType>,
        lanes: u32,
    },

    // === User-defined types ===
    /// Reference to a Struct/Class/Trait/Enum/Alias by interned id.
    User(TypeId),

    /// A **trait applied to type arguments** — `Source<i32>` written in a
    /// type position (a parameter, a field, a local, a return, an argument).
    ///
    /// A class application is monomorphised: `Box<i32>` is a second
    /// `HirTypeDef` with its own `TypeId`, which is where its arguments live.
    /// A trait application has no such second id — one declaration carries the
    /// dispatch rows, the conformance edges and the RTTI path, and every
    /// implementer's clause binds to it — so the arguments ride here, on the
    /// type, and are what a call through the value substitutes into the
    /// contract's `TypeParam(i)` slots.
    ///
    /// A *bare* trait reference writes no arguments and stays
    /// [`HirType::User`]: the contract it names is the trait's own, and its
    /// `TypeParam` slots have nothing to bind them.
    ///
    /// The value is a plain object pointer either way — this variant types it,
    /// it does not change its representation.
    TraitObject {
        trait_id: TypeId,
        args: Vec<HirType>,
    },

    // === Generics ===
    /// Reference to a type parameter declared on the enclosing
    /// generic class (`T` in `class Box<T> { ... }`). `idx` is the
    /// position in the enclosing class's `type_params` list — 0 for
    /// `T` in `<T>`, 0 for `K` and 1 for `V` in `<K, V>`.
    ///
    /// User-call-site sema substitutes `TypeParam(i) → type_args[i]`
    /// when instantiating a generic class.
    ///
    /// The substituted clones are what codegen lowers; the template bodies
    /// still carry `TypeParam` but are never called (codegen's `type_mapper`
    /// renders them as an `i8` placeholder so the template bitcode emits
    /// without crashing — see `axle_codegen::hir_codegen::types`).
    TypeParam(u32),

    // === Error recovery ===
    /// Placeholder for already-errored subtrees. Distinct from
    /// [`HirType::Unit`] so `Unit` can continue to mean "real void" for `fn f()
    /// : void { … }` signatures.
    ///
    /// Sema emits this after pushing a diagnostic; downstream passes
    /// short-circuit on it instead of cascading follow-up errors. Codegen must
    /// never see it — it would have bailed out before then.
    Error,
}

impl HirType {
    /// The owning-pointer shape of a class receiver:
    /// `HeapOwned<User(class)>`.
    ///
    /// This is the ABI form every `self`/`self` receiver and every
    /// synthesised destructor parameter carries — a class instance
    /// crosses a call boundary by owning pointer, never by value.
    /// Centralised so the receiver-passing convention has one home:
    /// were it to change, the synthesised-dtor receiver, the field
    /// cleanup receiver, and the `self`-param builder all move together
    /// instead of drifting site by site.
    pub fn heap_owned_class(class: TypeId) -> Self {
        HirType::HeapOwned(Box::new(HirType::User(class)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn primitives_classification() {
        assert!(HirType::I32.is_integer());
        assert!(HirType::F64.is_float());
        assert!(HirType::I8.is_numeric());
        assert!(!HirType::Bool.is_numeric());
        assert!(HirType::Bool.is_bool());
    }

    #[test]
    fn range_elem_reads_payload_else_none() {
        let range = HirType::Range(Box::new(HirType::I64));
        assert_eq!(range.range_elem(), Some(&HirType::I64));
        // Non-range types — including a pointer-wrapped range — yield
        // None (the accessor does not peel; sema stamps a bare Range).
        assert_eq!(HirType::I32.range_elem(), None);
        let wrapped = HirType::HeapOwned(Box::new(HirType::Range(Box::new(HirType::I32))));
        assert_eq!(wrapped.range_elem(), None);
    }

    #[test]
    fn pointer_like_classification() {
        let arena = HirType::ArenaRef(Box::new(HirType::I32), ArenaId::new(0));
        assert!(arena.is_pointer_like());
        assert!(!HirType::I32.is_pointer_like());
    }

    #[test]
    fn mono_dimension_primitives() {
        assert_eq!(HirType::I8.mono_dimension(), Some("i32"));
        assert_eq!(HirType::I16.mono_dimension(), Some("i32"));
        assert_eq!(HirType::I32.mono_dimension(), Some("i32"));
        assert_eq!(HirType::Bool.mono_dimension(), Some("i32"));
        assert_eq!(HirType::Char.mono_dimension(), Some("i32"));
        assert_eq!(HirType::I64.mono_dimension(), Some("i64"));
        assert_eq!(HirType::F32.mono_dimension(), Some("f64"));
        assert_eq!(HirType::F64.mono_dimension(), Some("f64"));
        assert_eq!(HirType::String.mono_dimension(), Some("string"));
    }

    #[test]
    fn mono_dimension_class_wrappers_return_none() {
        // Class-type collapse needs program context: every class
        // instance is a 64-bit value at the ABI boundary, and sema's
        // `mono_dimension_in` collapses them onto "i64". The pure
        // HirType method defers rather than guessing.
        let user = HirType::User(TypeId::new(7));
        assert_eq!(user.mono_dimension(), None);
        let heap_owned_class = HirType::HeapOwned(Box::new(HirType::User(TypeId::new(7))));
        assert_eq!(heap_owned_class.mono_dimension(), None);
        let heap_shared = HirType::HeapShared(Box::new(HirType::User(TypeId::new(7))));
        assert_eq!(heap_shared.mono_dimension(), None);
        let borrow = HirType::Borrow(Box::new(HirType::String));
        assert_eq!(borrow.mono_dimension(), None);
    }

    #[test]
    fn mono_dimension_unsupported_returns_none() {
        let arr = HirType::Array {
            elem: Box::new(HirType::I32),
            size: ArraySize::Dynamic,
        };
        assert_eq!(arr.mono_dimension(), None);
        let tup = HirType::Tuple(vec![HirType::I32, HirType::I32].into());
        assert_eq!(tup.mono_dimension(), None);
        assert_eq!(HirType::Unit.mono_dimension(), None);
        assert_eq!(HirType::Error.mono_dimension(), None);
        let nullable = HirType::Nullable(Box::new(HirType::I32));
        assert_eq!(nullable.mono_dimension(), None);
    }

    #[test]
    fn array_roundtrip() {
        let a = HirType::Array {
            elem: Box::new(HirType::I64),
            size: ArraySize::Static(10),
        };
        let b = a.clone();
        assert_eq!(a, b);
    }

    #[test]
    fn peel_to_addressable_root_strips_nested_wrappers() {
        // Borrow<HeapOwned<ArenaRef<I32>>> → I32
        let inner = HirType::I32;
        let arena = HirType::ArenaRef(Box::new(inner), ArenaId::new(0));
        let owned = HirType::HeapOwned(Box::new(arena));
        let borrowed = HirType::Borrow(Box::new(owned));
        assert_eq!(borrowed.peel_to_addressable_root(), &HirType::I32);

        // Plain primitive returns itself.
        assert_eq!(HirType::Bool.peel_to_addressable_root(), &HirType::Bool);

        // Nullable is NOT peeled — it's a value-level option.
        let nullable = HirType::Nullable(Box::new(HirType::I32));
        assert_eq!(nullable.peel_to_addressable_root(), &nullable);
    }

    #[test]
    fn peel_pointer_strips_one_wrapper() {
        let h = HirType::HeapOwned(Box::new(HirType::I32));
        assert_eq!(h.peel_pointer(), Some(&HirType::I32));
        assert_eq!(HirType::I32.peel_pointer(), None);
        // `Nullable` is value-level, not a pointer wrapper.
        let n = HirType::Nullable(Box::new(HirType::I32));
        assert_eq!(n.peel_pointer(), None);
    }

    #[test]
    fn peel_array_sees_through_pointer_wrappers() {
        let arr = HirType::Array {
            elem: Box::new(HirType::I64),
            size: ArraySize::Static(4),
        };
        let h = HirType::HeapOwned(Box::new(arr));
        match h.peel_array() {
            Some(HirType::Array { elem, size }) => {
                assert_eq!(elem.as_ref(), &HirType::I64);
                assert_eq!(*size, ArraySize::Static(4));
            }
            other => panic!("expected Array, got {:?}", other),
        }
        assert_eq!(HirType::I32.peel_array(), None);
    }

    #[test]
    fn peel_indexable_collapses_pointer_to_array_and_pointer_to_elem() {
        let arr = HirType::Array {
            elem: Box::new(HirType::I64),
            size: ArraySize::Static(4),
        };
        let p_arr = HirType::HeapOwned(Box::new(arr));
        let p_elem = HirType::HeapOwned(Box::new(HirType::I64));
        assert_eq!(p_arr.peel_indexable(), Some(&HirType::I64));
        assert_eq!(p_elem.peel_indexable(), Some(&HirType::I64));
        assert_eq!(HirType::Bool.peel_indexable(), None);
    }

    /// `p[i]` is `*p` at a stride, so the two peelers must agree on the
    /// pointee of a `ptr<T>`. When they disagreed, sema typed the index
    /// forms as `Unit` — silently absorbed on the read side and
    /// reported as "a slot of type void" on the write side.
    #[test]
    fn test_peel_indexable_typed_raw_pointer_matches_peel_pointer() {
        let typed = HirType::Ptr(Some(Box::new(HirType::I8)));
        assert_eq!(typed.peel_indexable(), Some(&HirType::I8));
        assert_eq!(typed.peel_indexable(), typed.peel_pointer());
        // An opaque `ptr` has no pointee, so an element GEP has no
        // stride to walk — both peelers refuse it.
        let opaque = HirType::Ptr(None);
        assert_eq!(opaque.peel_indexable(), None);
        assert_eq!(opaque.peel_pointer(), None);
    }

    /// A typed raw pointer keeps its buffer address in its own storage
    /// slot, so the index path must load the slot first — while it is
    /// deliberately *not* `is_pointer_like` (that answers an ownership
    /// question, and a raw pointer owns nothing). The two facts are
    /// separate, and only the storage one governs the GEP base.
    #[test]
    fn test_slot_holds_buffer_pointer_covers_typed_raw_pointer() {
        let typed = HirType::Ptr(Some(Box::new(HirType::I8)));
        assert!(typed.slot_holds_buffer_pointer());
        assert!(!typed.is_pointer_like());

        let dynamic = HirType::Array {
            elem: Box::new(HirType::I64),
            size: ArraySize::Dynamic,
        };
        assert!(dynamic.slot_holds_buffer_pointer());
        assert!(HirType::HeapOwned(Box::new(HirType::I64)).slot_holds_buffer_pointer());

        // An inline `T[N]` *is* the buffer: GEP its slot directly.
        let inline = HirType::Array {
            elem: Box::new(HirType::I64),
            size: ArraySize::Static(4),
        };
        assert!(!inline.slot_holds_buffer_pointer());
        assert!(!HirType::I32.slot_holds_buffer_pointer());
    }

    #[test]
    fn simd_vec_variant_round_trips() {
        let v = HirType::Vec {
            elem: Box::new(HirType::F32),
            lanes: 8,
        };
        assert_eq!(v.clone(), v);
        assert!(!v.is_pointer_like());
        assert!(!v.is_numeric());
        assert_eq!(v.peel_array(), None);
        assert_eq!(v.peel_indexable(), None);
        assert_eq!(v.peel_pointer(), None);
        assert_eq!(v.peel_to_addressable_root(), &v);
    }

    #[test]
    fn function_sig_struct() {
        let sig = FunctionSig {
            params: vec![HirType::I32, HirType::String],
            return_type: Box::new(HirType::Bool),
            is_async: false,
            is_variadic: false,
            abi: FnAbi::Axle,
        };
        assert_eq!(sig.params.len(), 2);
    }
}

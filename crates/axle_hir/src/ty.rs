//! `HirType` — the fully-resolved type representation used by the
//! HIR.
//!
//! Unlike `axle_ast::AxleType`, `HirType`:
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

use crate::ids::{ArenaId, TypeId};

/// Compile-time array size.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ArraySize {
    /// Fixed-size array known at compile time.
    Static(u64),
    /// Dynamic-length array (length lives at runtime alongside the ptr).
    Dynamic,
}

/// Signature of a function-typed value: parameter types + return type.
///
/// Note: this describes a first-class function value. The declared
/// signature of a top-level function lives on [`crate::HirFunction`]
/// directly.
#[derive(Debug, Clone, PartialEq)]
pub struct FunctionSig {
    pub params: Vec<HirType>,
    pub return_type: Box<HirType>,
    pub is_async: bool,
    pub is_variadic: bool,
}

/// Fully-resolved HIR type.
///
/// Note: `PartialEq` but not `Eq` — `Function` and `Tuple` carry
/// `Vec<HirType>` so strict `Eq` on floating-point-embedded types
/// would need more care. Callers that key maps on types should
/// intern via [`TypeId`] instead.
#[derive(Debug, Clone, PartialEq)]
pub enum HirType {
    // === Primitives ===
    I8,
    I16,
    I32,
    I64,
    F32,
    F64,
    Bool,
    /// Unicode codepoint (32 bits).
    Char,
    /// Unit / void — emitted whenever a statement needs an expression.
    Unit,
    /// Runtime-managed string ({ ptr<i8>, i64 length }).
    String,

    // === Memory-aware pointer variants ===
    /// Reference into an arena scope — freed when the arena resets.
    ArenaRef(Box<HirType>, ArenaId),
    /// Owning heap allocation — freed by `free()` / drop.
    HeapOwned(Box<HirType>),
    /// Reference-counted shared heap allocation.
    HeapShared(Box<HirType>),
    /// Borrowed reference (`&T`) — transient, non-owning.
    Borrow(Box<HirType>),

    // === Composites ===
    Array {
        elem: Box<HirType>,
        size: ArraySize,
    },
    Tuple(Vec<HirType>),
    Function(FunctionSig),

    // === Async ===
    Future(Box<HirType>),
    AsyncFuture(Box<HirType>),

    // === Nullable wrapper ===
    Nullable(Box<HirType>),

    // === Range (as produced by `start..end` / `start..=end`) ===
    Range(Box<HirType>),

    // === SIMD vector types ===
    /// Fixed-lane SIMD vector — `f32x8`, `i32x4`, … Lowers to LLVM
    /// `<lanes x elem>`. `elem` must be a numeric scalar primitive.
    Vec {
        elem: Box<HirType>,
        lanes: u32,
    },

    // === User-defined types ===
    /// Reference to a Struct/Class/Interface/Enum/Alias by interned id.
    User(TypeId),

    // === Generics ===
    /// Reference to a type parameter declared on the enclosing
    /// generic class (`T` in `class Box<T> { ... }`). `idx` is the
    /// position in the enclosing class's `type_params` list — 0 for
    /// `T` in `<T>`, 0 for `K` and 1 for `V` in `<K, V>`.
    ///
    /// User-call-site sema substitutes `TypeParam(i) → type_args[i]`
    /// when instantiating a generic class. The substituted clones
    /// are what codegen lowers; the template bodies still carry
    /// `TypeParam` but are never called (codegen's `type_mapper`
    /// renders them as an `i8` placeholder so the template bitcode
    /// emits without crashing — see
    /// `axle_codegen::hir_codegen::types`).
    TypeParam(u32),

    // === Error recovery ===
    /// Placeholder for already-errored subtrees. Distinct from
    /// [`HirType::Unit`] so `Unit` can continue to mean "real void"
    /// for `fn f() : void { … }` signatures. Sema emits this after
    /// pushing a diagnostic; downstream passes short-circuit on it
    /// instead of cascading follow-up errors. Codegen must never see
    /// it — it would have bailed out before then.
    Error,
}

impl HirType {
    /// `true` for any signed integer primitive.
    pub fn is_integer(&self) -> bool {
        matches!(
            self,
            HirType::I8 | HirType::I16 | HirType::I32 | HirType::I64
        )
    }

    /// `true` for `f32` or `f64`.
    pub fn is_float(&self) -> bool {
        matches!(self, HirType::F32 | HirType::F64)
    }

    /// `true` if the type is numeric (integer or float).
    pub fn is_numeric(&self) -> bool {
        self.is_integer() || self.is_float()
    }

    /// `true` for `Bool`.
    pub fn is_bool(&self) -> bool {
        matches!(self, HirType::Bool)
    }

    /// `true` for `String`.
    pub fn is_string(&self) -> bool {
        matches!(self, HirType::String)
    }

    /// Scalar types passed by value with no aliasing potential —
    /// integers, floats, chars, booleans, `Unit`, and the `Error`
    /// sentinel. A callee receiving one of these cannot reach a
    /// caller-visible address through the argument.
    pub fn is_by_value_scalar(&self) -> bool {
        matches!(
            self,
            HirType::I8
                | HirType::I16
                | HirType::I32
                | HirType::I64
                | HirType::F32
                | HirType::F64
                | HirType::Bool
                | HirType::Char
                | HirType::Unit
                | HirType::Error
        )
    }

    /// ABI mono dimension for stdlib generic FFI mangling — the
    /// **primitive-only** subset that needs no program context.
    ///
    /// Returns:
    ///
    /// - `"i32"` — `i8` / `i16` / `i32` / `Bool` / `Char`.
    /// - `"i64"` — `i64`.
    /// - `"f64"` — `f32` / `f64`.
    /// - `"string"` — `String` (crosses as `AxleString`).
    /// - `None` — everything else, **including class / pointer-wrapped
    ///   types**. Class instances need the surrounding program's
    ///   `stdlib_handle_classes` set to know whether their runtime
    ///   representation is an i32 handle (`Some("i32")`) or an
    ///   8-byte heap pointer (`Some("i64")`). Use the sema-level
    ///   `mono_dimension_in(prog, ty)` helper for that.
    ///
    /// Aggregates (`Array`, `Tuple`, `Range`, `Function`, `Future`,
    /// SIMD `Vec`, `Nullable`) also return `None` — they have no
    /// flat ABI representation as a single FFI slot. A `TypeParam`
    /// returns `None` too: reaching this method with one is a sema
    /// bug (substitution should have happened first), and `None`
    /// surfaces a diagnostic rather than mangling a nonsense
    /// symbol.
    pub fn mono_dimension(&self) -> Option<&'static str> {
        match self {
            HirType::I8 | HirType::I16 | HirType::I32 | HirType::Bool | HirType::Char => {
                Some("i32")
            }
            HirType::I64 => Some("i64"),
            HirType::F32 | HirType::F64 => Some("f64"),
            HirType::String => Some("string"),
            // Class types need program context — they collapse to
            // `"i32"` (stdlib handle classes) or `"i64"` (heap-
            // allocated user classes carried as 8-byte pointers).
            // Without context we can't distinguish; defer to the
            // sema helper.
            HirType::HeapOwned(_)
            | HirType::HeapShared(_)
            | HirType::Borrow(_)
            | HirType::ArenaRef(..)
            | HirType::User(_) => None,
            // Structural composites — no flat ABI representation.
            HirType::Unit
            | HirType::Error
            | HirType::Array { .. }
            | HirType::Tuple(_)
            | HirType::Function(_)
            | HirType::Future(_)
            | HirType::AsyncFuture(_)
            | HirType::Nullable(_)
            | HirType::Range(_)
            | HirType::Vec { .. } => None,
            HirType::TypeParam(_) => None,
        }
    }

    /// `true` for any of the memory-aware pointer variants.
    pub fn is_pointer_like(&self) -> bool {
        matches!(
            self,
            HirType::ArenaRef(..)
                | HirType::HeapOwned(_)
                | HirType::HeapShared(_)
                | HirType::Borrow(_)
        )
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
        matches!(
            self,
            HirType::I8
                | HirType::I16
                | HirType::I32
                | HirType::I64
                | HirType::F32
                | HirType::F64
                | HirType::Bool
                | HirType::Char
                | HirType::Unit
                | HirType::Error
                | HirType::String
                | HirType::HeapOwned(_)
                | HirType::HeapShared(_)
                | HirType::Borrow(_)
                | HirType::ArenaRef(..)
                | HirType::Nullable(_)
        )
    }

    /// Recursively strip every memory-aware pointer wrapper
    /// (`HeapOwned` / `HeapShared` / `Borrow` / `ArenaRef`) and
    /// return the addressable root underneath — typically `User`,
    /// `Array`, `Tuple`, `Nullable`, or a primitive. **Does not
    /// peel `Nullable`**: that is a value-level option carrying
    /// its own runtime tag, not a memory indirection. Callers
    /// that need to look through `Nullable` (e.g. RTTI on
    /// `Nullable<Foo>` to recover the class id) should recurse
    /// into the inner type explicitly after calling this method.
    pub fn peel_to_addressable_root(&self) -> &HirType {
        match self {
            HirType::HeapOwned(inner)
            | HirType::HeapShared(inner)
            | HirType::Borrow(inner)
            | HirType::ArenaRef(inner, _) => inner.peel_to_addressable_root(),
            // Every other variant is the addressable root: an
            // exhaustive list — wildcard would silently absorb
            // future variants and break the strict workspace lint.
            HirType::I8
            | HirType::I16
            | HirType::I32
            | HirType::I64
            | HirType::F32
            | HirType::F64
            | HirType::Bool
            | HirType::Char
            | HirType::Unit
            | HirType::String
            | HirType::Array { .. }
            | HirType::Tuple(_)
            | HirType::Function(_)
            | HirType::Future(_)
            | HirType::AsyncFuture(_)
            | HirType::Nullable(_)
            | HirType::Range(_)
            | HirType::Vec { .. }
            | HirType::User(_)
            | HirType::Error
            | HirType::TypeParam(_) => self,
        }
    }

    /// Strip exactly one pointer wrapper (`HeapOwned` / `HeapShared`
    /// / `Borrow` / `ArenaRef`). Returns `None` for non-pointer
    /// types — including `Nullable`, which is a value-level option
    /// rather than a memory wrapper.
    ///
    /// Match arms are exhaustive (no `_`) so adding a new
    /// `HirType` variant forces a compile-time decision.
    pub fn peel_pointer(&self) -> Option<&HirType> {
        match self {
            HirType::HeapOwned(inner)
            | HirType::HeapShared(inner)
            | HirType::Borrow(inner)
            | HirType::ArenaRef(inner, _) => Some(inner),
            HirType::I8
            | HirType::I16
            | HirType::I32
            | HirType::I64
            | HirType::F32
            | HirType::F64
            | HirType::Bool
            | HirType::Char
            | HirType::Unit
            | HirType::String
            | HirType::Array { .. }
            | HirType::Tuple(_)
            | HirType::Function(_)
            | HirType::Future(_)
            | HirType::AsyncFuture(_)
            | HirType::Nullable(_)
            | HirType::Range(_)
            | HirType::Vec { .. }
            | HirType::User(_)
            | HirType::Error
            | HirType::TypeParam(_) => None,
        }
    }

    /// Peel through pointer / `Nullable` wrappers and return the
    /// innermost `Array { elem, size }` variant itself (not the
    /// element type — call [`HirType::peel_indexable`] for that, or
    /// pattern-match the returned `&HirType::Array { .. }` to read
    /// `size`). Buffer pointer wrappers (`HeapOwned<Array<T>>`,
    /// `Borrow<Array<T>>`, …) are transparent.
    pub fn peel_array(&self) -> Option<&HirType> {
        match self {
            HirType::Array { .. } => Some(self),
            HirType::HeapOwned(inner)
            | HirType::HeapShared(inner)
            | HirType::Borrow(inner)
            | HirType::Nullable(inner) => inner.peel_array(),
            HirType::ArenaRef(inner, _) => inner.peel_array(),
            HirType::I8
            | HirType::I16
            | HirType::I32
            | HirType::I64
            | HirType::F32
            | HirType::F64
            | HirType::Bool
            | HirType::Char
            | HirType::Unit
            | HirType::String
            | HirType::Tuple(_)
            | HirType::Function(_)
            | HirType::Future(_)
            | HirType::AsyncFuture(_)
            | HirType::Range(_)
            | HirType::Vec { .. }
            | HirType::User(_)
            | HirType::Error
            | HirType::TypeParam(_) => None,
        }
    }

    /// Element type of an indexable value: array element, or the
    /// element type behind a pointer wrapper. `Heap<Array<T>>` and
    /// `Heap<T>` both peel to `T` — `malloc<T>(count)` produces the
    /// latter, `T[count]` the former, and indexing wants `T` either
    /// way. Peels through `Nullable` wrappers.
    pub fn peel_indexable(&self) -> Option<&HirType> {
        match self {
            HirType::Array { elem, .. } => Some(elem),
            HirType::HeapOwned(inner)
            | HirType::HeapShared(inner)
            | HirType::Borrow(inner)
            | HirType::ArenaRef(inner, _) => Some(match inner.as_ref() {
                HirType::Array { elem, .. } => elem,
                inner_ty @ (HirType::I8
                | HirType::I16
                | HirType::I32
                | HirType::I64
                | HirType::F32
                | HirType::F64
                | HirType::Bool
                | HirType::Char
                | HirType::Unit
                | HirType::String
                | HirType::ArenaRef(..)
                | HirType::HeapOwned(_)
                | HirType::HeapShared(_)
                | HirType::Borrow(_)
                | HirType::Tuple(_)
                | HirType::Function(_)
                | HirType::Future(_)
                | HirType::AsyncFuture(_)
                | HirType::Nullable(_)
                | HirType::Range(_)
                | HirType::Vec { .. }
                | HirType::User(_)
                | HirType::Error
                | HirType::TypeParam(_)) => inner_ty,
            }),
            HirType::Nullable(inner) => inner.peel_indexable(),
            HirType::I8
            | HirType::I16
            | HirType::I32
            | HirType::I64
            | HirType::F32
            | HirType::F64
            | HirType::Bool
            | HirType::Char
            | HirType::Unit
            | HirType::String
            | HirType::Tuple(_)
            | HirType::Function(_)
            | HirType::Future(_)
            | HirType::AsyncFuture(_)
            | HirType::Range(_)
            | HirType::Vec { .. }
            | HirType::User(_)
            | HirType::Error
            | HirType::TypeParam(_) => None,
        }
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
        // Class-type collapse is program-context-dependent (stdlib
        // handle class → "i32", user heap class → "i64"). The pure
        // HirType method defers — a sema helper does the real
        // resolution with access to `stdlib_handle_classes`.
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
        let tup = HirType::Tuple(vec![HirType::I32, HirType::I32]);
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
        let arena = HirType::ArenaRef(Box::new(inner.clone()), ArenaId::new(0));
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
        };
        assert_eq!(sig.params.len(), 2);
    }
}

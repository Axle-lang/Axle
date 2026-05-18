//! Type predicates and ABI-dimension classification on [`HirType`].

use super::HirType;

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
}

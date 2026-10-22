//! `HirTypeRef` — the shallow type language of the blob — and `Visibility`.

use serde::{Deserialize, Serialize};

/// Visibility of a class member or a module-level declaration.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Visibility {
    #[default]
    Public,
    /// The source ladder's `pub(derived)`, carried across the blob.
    Derived,
    Private,
}

impl Visibility {
    /// The visibility a member's *name* declares under the language's
    /// convention: a `__`-prefixed **simple** name (past any `Class.` /
    /// `Class::` qualifier) is `Private` — rejected at any call site outside its
    /// own class — otherwise `Public`. This is the single derivation of
    /// method privacy from the name; the `HirFunctionBuilder` calls it once at
    /// build time to stamp `HirFunction::visibility`, so downstream analyses read
    /// the stamped field instead of re-parsing the name.
    pub fn of_member_name(name: &str) -> Self {
        match name.rsplit(['.', ':']).next() {
            Some(simple) if simple.starts_with("__") => Visibility::Private,
            _ => Visibility::Public,
        }
    }
}

/// Shallow reference to an Axle type. Covers every shape that
/// can appear in a function signature, a field type, or a type
/// alias target. Nested structure is preserved but the `User`
/// variant is a plain name — resolution back to a
/// `HirTypeExport` happens lazily via `StdlibMetadata::lookup_type`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum HirTypeRef {
    Void,
    Bool,
    I8,
    I16,
    I32,
    I64,
    U8,
    U16,
    U32,
    U64,
    F32,
    F64,
    Char,
    String,
    /// Reference to a named type by fully-qualified name
    /// (`"std/io::File"`). Loaders resolve against
    /// `StdlibMetadata::lookup_type` on demand.
    User(String),
    /// Heap-allocated owning pointer.
    HeapOwned(Box<HirTypeRef>),
    /// Reference-counted shared pointer.
    HeapShared(Box<HirTypeRef>),
    /// Arena-allocated borrow.
    ArenaRef(Box<HirTypeRef>),
    /// Non-owning borrow (compiler-inferred lifetime).
    Borrow(Box<HirTypeRef>),
    /// Nullable wrapper — `null` is a valid inhabitant.
    Nullable(Box<HirTypeRef>),
    /// Fixed-size or dynamic array.
    Array {
        elem: Box<HirTypeRef>,
        /// `Some(n)` for statically-sized, `None` for dynamic.
        size: Option<u64>,
    },
    /// Positional tuple.
    Tuple(Vec<HirTypeRef>),
    /// Half-open or closed range.
    Range(Box<HirTypeRef>),
    /// Concurrency handle — the one handle type both execution backings
    /// share.
    Future(Box<HirTypeRef>),
    /// Raw pointer: opaque (`None`) or element-typed (`Some(T)`).
    /// Lowers to LLVM opaque `ptr` regardless of `T` — the inner
    /// type is an Axle-side typing constraint only. Used by stdlib
    /// FFI declarations to expose libc / libm signatures.
    Ptr(Option<Box<HirTypeRef>>),
    /// Reference to a generic type parameter declared on the
    /// enclosing class (e.g. `T` in `class ArrayList<T>`). `idx`
    /// is the position in the class's `generic_params` list.
    /// User-compilation sema substitutes this with the concrete
    /// type arg at each instantiation site.
    TypeParam(u32),
    /// A first-class function type — a comparator / callback parameter
    /// such as `cmp : (T, T) => i32`. Its component types round-trip too
    /// (a `TypeParam` inside substitutes per instantiation), so a generic
    /// method taking a function value survives the metadata boundary.
    Function {
        params: Vec<HirTypeRef>,
        return_type: Box<HirTypeRef>,
        is_async: bool,
        is_variadic: bool,
    },
}

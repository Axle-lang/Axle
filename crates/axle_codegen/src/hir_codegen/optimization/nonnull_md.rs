//! `!nonnull` + `!dereferenceable[_or_null]` + `!noundef` on **loads**.
//!
//! Mirrors the parameter-side `param_attrs::nullness` but applies to
//! pointer values pulled out of memory: when codegen loads a
//! `HeapOwned` / `HeapShared` / `Borrow` field it knows the result is
//! non-null and well-formed; loading a `Nullable<T>` skips the
//! `!nonnull` but still carries `!dereferenceable_or_null`.
//!
//! Filled in P2.6 from audit items 3.1.30, 3.1.31, 3.1.32, 3.1.35.

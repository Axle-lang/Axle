//! Which representation a `T | null` takes.
//!
//! One rule, two very different readers. Sema asks it to decide whether a
//! nullable parameter carries a pointer (which is what an LLVM
//! pointee-relative attribute may be stamped on), and codegen asks it to
//! pick the LLVM type. They must give the same answer: an attribute
//! describing a slot the emitter did not emit is a wrong attribute, not a
//! missing one.
//!
//! The rule itself is short — **is the payload pointer-shaped**. A
//! pointer-shaped payload has a spare bit pattern to spend on `null`, so
//! `T | null` is just `T` with the null pointer as the sentinel. A payload
//! that is laid out inline has none: `0` is a valid `i32`, a `struct` and a
//! tuple are their fields, a static array is its slots, so the null has to be carried alongside as a flag —
//! the tagged `{ i1 present, T value }` pair.
//!
//! Only the `User(id)` case needs more than the type: a class, an
//! exception and a trait are references, a `struct` and an `enum` are
//! values, and telling them apart needs the type *definition*. That is
//! what `tagged_user_ids` carries — the set is built once by
//! [`HirProgram::tagged_nullable_user_ids`](crate::HirProgram::tagged_nullable_user_ids),
//! so a consumer that cannot reach the program still asks this rule
//! rather than restating it.

use std::collections::HashSet;

use super::HirType;

/// `true` when `T | null` over `inner` lowers to the tagged
/// `{ i1 present, T value }` pair rather than spending a sentinel.
///
/// `tagged_user_ids` holds the `User` ids whose values are laid out
/// inline — the value types, minus the stdlib handle classes, whose
/// runtime value is an `i64` with `0` as its own sentinel.
pub fn is_tagged(inner: &HirType, tagged_user_ids: &HashSet<u32>) -> bool {
    if let HirType::User(id) = inner {
        return tagged_user_ids.contains(&id.0);
    }
    inner.is_tagged_nullable_inner()
}

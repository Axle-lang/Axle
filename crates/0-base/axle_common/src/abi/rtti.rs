//! The runtime type tag — an object's identity, as it crosses a compilation.
//!
//! Every polymorphic class instance carries a `__type_id` in its header, at
//! the width [`TAG_KIND`] declares.
//! A trait call and an `x is T` both read it and compare it against the tag of
//! each candidate class, so the writer and every reader must agree on what the
//! number means.
//!
//! They are not always the same compilation. The standard library compiles
//! each `.axle` module to its own bitcode blob and the blobs are merged into
//! the user's program, so an object can be **built** by one unit and
//! **dispatched** by another: `new File(p).openRead()` allocates inside
//! `std/io`'s blob, while the `switch` that selects the trait body is emitted
//! where the user wrote the call.
//!
//! A `TypeId` cannot be that number. It is a dense index minted in
//! registration order within one compilation, so the same class is `8` in one
//! unit and `21` in another — the stamp and the switch then disagree, every
//! case misses, and the program aborts on a receiver whose class plainly
//! implements the trait. Nothing is refused at build time, because each unit
//! is internally consistent.
//!
//! So the tag is derived from the class's **qualified name** — the identity
//! that already survives leaving a compilation, and the same key the TBAA type
//! nodes are built from for exactly this reason. Two units that name one class
//! compute one tag, whatever order either registered its types in.
//!
//! A **throwable** class is the exception, and does not come through here: its
//! identity already crosses by name through the runtime's exception-class
//! registry (`axle_register_exception_class`), which the entry point fills
//! with the ids of the unit that owns `main`, and the payload the runtime
//! builds carries that id. Two bridges over one identity would have to be kept
//! in step; there is one, and it is the registry's.

use crate::IntKind;

/// The machine width the tag occupies, on both sides of the bridge.
///
/// Unsigned, and named once rather than spelled at the slot that reserves it,
/// the constant each case compares against and the two loads that read it:
/// [`tag_for_name`] spreads its answer over the whole word, so a reader that
/// reached the slot one width narrower would fold two unrelated classes onto
/// one number and dispatch the wrong body — with no diagnostic, since each
/// half is internally consistent.
pub const TAG_KIND: crate::IntKind = IntKind::U32;

/// The tag *is* what [`tag_for_name`] returns, so the declared width is that
/// function's and not a choice a reader may revisit.
const _: () = assert!(TAG_KIND.bits() == u32::BITS);

/// The value a zeroed word takes, reserved so it is never a class's tag.
///
/// Freshly-allocated storage reads as zero, and so does a field of an object
/// whose header was never stamped. Neither is an instance of anything, and a
/// tag that collided with them would make a `switch` land on a real class for
/// memory that holds none.
pub const NO_TAG: u32 = 0;

/// The runtime tag of the class named `qualified_name`
/// (`"std/io.FileInputStream"`, or a bare `"Point"` where no declaring module
/// was recorded).
///
/// FNV-1a over the name's bytes. The choice is not about hash quality: what is
/// required is that it be **fixed** — the same bytes must give the same tag in
/// every compilation, on every host, in every version that links against a
/// blob built by another. So the algorithm is written out here rather than
/// taken from a library whose defaults may be seeded or may change, and it is
/// part of the ABI: changing it invalidates every previously built `stdlib.bc`.
///
/// [`NO_TAG`] is stepped over rather than returned, so no name maps onto the
/// value zeroed memory already has.
///
/// A hash is not an injection, and two names *can* land on one tag. That is
/// not left to chance: the emitting side checks the program's classes for a
/// duplicate and refuses to build, so the collision is a diagnostic rather
/// than a wrong dispatch.
#[must_use]
pub fn tag_for_name(qualified_name: &str) -> u32 {
    const OFFSET_BASIS: u32 = 0x811c_9dc5;
    const PRIME: u32 = 0x0100_0193;
    let mut hash = OFFSET_BASIS;
    for byte in qualified_name.as_bytes() {
        hash ^= u32::from(*byte);
        hash = hash.wrapping_mul(PRIME);
    }
    if hash == NO_TAG {
        1
    } else {
        hash
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The property the whole mechanism rests on: the tag is a function of the
    /// name and of nothing else — not of registration order, not of which unit
    /// is compiling.
    #[test]
    fn test_tag_for_name_is_a_function_of_the_name_alone() {
        assert_eq!(
            tag_for_name("std/io.FileInputStream"),
            tag_for_name("std/io.FileInputStream")
        );
        assert_ne!(
            tag_for_name("std/io.FileInputStream"),
            tag_for_name("std/net.SocketInputStream")
        );
    }

    /// The module is part of the identity: two classes may share a bare name
    /// in different modules and must not share a tag.
    #[test]
    fn test_tag_for_name_separates_two_modules_sharing_a_name() {
        assert_ne!(
            tag_for_name("std/io.Buffer"),
            tag_for_name("std/net.Buffer")
        );
    }

    /// Zeroed memory is not an instance of anything.
    #[test]
    fn test_tag_for_name_never_returns_the_reserved_zero() {
        // The FNV-1a of this input is 0 before the step-over
        // (`0x811c9dc5` unchanged by an empty name is not zero, so drive the
        // property through the function's own guarantee over a wide sample).
        for n in 0..20_000u32 {
            assert_ne!(tag_for_name(&format!("m.C{n}")), NO_TAG);
        }
    }

    /// Written out rather than taken from a library, because the value is part
    /// of the ABI: a blob built yesterday must dispatch against a program
    /// built today. Pinned against the published FNV-1a vector so a rewrite
    /// that "kept the same idea" cannot silently change it.
    #[test]
    fn test_tag_for_name_matches_the_published_fnv1a_vector() {
        assert_eq!(tag_for_name("a"), 0xe40c_292c);
        assert_eq!(tag_for_name("foobar"), 0xbf9c_f968);
    }
}

//! The one projection from `HirType` onto [`Abi64Encoding`] — how a value
//! crosses the uniform `i64` slot a spawned task's result rides.
//!
//! Entry: a declared result type. Exit: the encoding both directions read, or
//! `None` for a type the slot cannot carry.
//!
//! # Why this is one function and not two matches
//!
//! A `spawn`'s result is encoded on the worker thread and decoded on the
//! awaiting one. The two conversions must be exact inverses, and when each is
//! written as its own `match` over `HirType` nothing holds them together
//! except the discipline of whoever edits one of them. `builder/abi64.rs` says
//! what that costs:
//!
//! > The failure mode when they are written as two independent `match`es is
//! > the worst kind available — a value silently corrupted across a thread
//! > boundary, surfacing far from the site that encoded it, with no
//! > diagnostic.
//!
//! So the type decides the encoding here, once, and
//! [`FnBuilder::widen_to_abi64`](axle_codegen_kernel::FnBuilder::widen_to_abi64)
//! and its `narrow_from_abi64` twin are two projections of that one value. A
//! variant added to `Abi64Encoding` breaks both directions in the kernel; a
//! variant added to `HirType` breaks the match below. Reciprocity stops being
//! a sentence.
//!
//! # What `None` means, and why it is not a gap
//!
//! Sema's async return-type gate (E0729) refuses a result type the round trip
//! cannot carry, so a `None` reaching a caller is a sema ↔ codegen drift
//! rather than a feature a user is missing. Both callers surface it as a typed
//! internal error, which is what they did before this existed.
//!
//! The match is exhaustive over `HirType` on purpose: a new variant must be
//! classified by hand rather than fall into a wildcard that answers "cannot
//! cross" for something that can, or — worse — the reverse.

use axle_codegen_kernel::Abi64Encoding;
use axle_hir::HirType;

use crate::hir_codegen::ProgramCodegen;

/// How a value of `ty` crosses the `i64` result slot, or `None` when it
/// cannot.
///
/// `cg` is consulted for one question only: whether a `User` type is a stdlib
/// handle class, whose value already *is* the `i64` registry handle and
/// therefore rides the slot unchanged rather than through a box.
pub(super) fn abi64_encoding_of(
    cg: &ProgramCodegen<'_, '_>,
    ty: &HirType,
) -> Option<Abi64Encoding> {
    match ty {
        HirType::Unit => Some(Abi64Encoding::Unit),

        // Never negative, so zero-extension is the reading that survives the
        // slot: a `bool` is one bit and a `char` is a Unicode scalar, which is
        // a non-negative 32-bit number.
        HirType::Bool => Some(Abi64Encoding::UnsignedInt { bits: 1 }),
        HirType::Char => Some(Abi64Encoding::UnsignedInt { bits: 32 }),

        HirType::I8 => Some(Abi64Encoding::SignedInt { bits: 8 }),
        HirType::I16 => Some(Abi64Encoding::SignedInt { bits: 16 }),
        HirType::I32 => Some(Abi64Encoding::SignedInt { bits: 32 }),
        HirType::I64 => Some(Abi64Encoding::SignedInt { bits: 64 }),

        // The bit pattern, not a numeric conversion: `f32` is extended to
        // `f64` first, and every finite `f32` round-trips exactly through it.
        HirType::F32 => Some(Abi64Encoding::FloatBits { bits: 32 }),
        HirType::F64 => Some(Abi64Encoding::FloatBits { bits: 64 }),

        // A reference of any tier is one machine word; the slot carries the
        // address and the ownership discipline is settled elsewhere.
        HirType::HeapOwned(_)
        | HirType::HeapShared(_)
        | HirType::HeapWeak(_)
        | HirType::ArenaRef(..)
        | HirType::Borrow(_)
        | HirType::String => Some(Abi64Encoding::Pointer),

        // A stdlib handle class's value *is* the `i64` registry handle, so it
        // rides the slot as itself. Every other user type is a composite and
        // takes the box.
        HirType::User(id) => Some(if cg.is_stdlib_handle(*id) {
            Abi64Encoding::SignedInt { bits: 64 }
        } else {
            Abi64Encoding::Boxed
        }),
        HirType::Tuple(_) | HirType::Array { .. } => Some(Abi64Encoding::Boxed),

        // Refused upstream by E0729, and named here rather than swept into a
        // wildcard so the refusal stays a decision. An unsigned integer has no
        // row because neither direction ever grew one; adding it is a row here
        // and nothing else, which is the point of the projection.
        HirType::U8
        | HirType::U16
        | HirType::U32
        | HirType::U64
        | HirType::Ptr(_)
        | HirType::Function(_)
        | HirType::Task(_)
        | HirType::Future(_)
        | HirType::Nullable(_)
        | HirType::Range(_)
        | HirType::Vec { .. }
        | HirType::TypeParam(_)
        | HirType::Error => None,
    }
}

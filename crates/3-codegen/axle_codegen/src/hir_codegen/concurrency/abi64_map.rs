//! The one projection from `HirType` onto [`Abi64Encoding`] — how a value
//! crosses the uniform `i64` slot a spawned task's result rides.
//!
//! Entry: a declared result type. Exit: the encoding both directions read, or
//! `None` for a type the slot cannot carry.
//!
//! # Why this is one function and not two matches
//!
//! A `spawn`'s result is encoded in the thunk and decoded at the consumption
//! site. The two conversions must be exact inverses, and when each is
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
//! [`FnBuilder::widen_to_abi64`](axle_codegen_kernel::ir::FnBuilder::widen_to_abi64)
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
//! internal error.
//!
//! The set this answers `Some` for is the set E0729 admits: both read
//! `HirType::is_handle_portable`, and `contract_tests` asserts the two coincide
//! over every variant.
//!
//! The match is exhaustive over `HirType` on purpose: a new variant must be
//! classified by hand rather than fall into a wildcard that answers "cannot
//! cross" for something that can, or — worse — the reverse.

use axle_hir::HirType;

use axle_codegen_kernel::widths::Abi64Encoding;

use crate::hir_codegen::ProgramCodegen;

/// How a value of `ty` crosses the `i64` result slot, or `None` when it
/// cannot.
///
/// `cg` answers one question — is this a stdlib handle class, bare or wrapped
/// in a tier — through the type mapper's `wraps_handle_class`, the predicate
/// that also lowers the wrapped form to `i64`, so the two cannot disagree on a
/// width. A handle's value *is* the `i64` registry handle and rides unboxed.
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

        HirType::U8 => Some(Abi64Encoding::UnsignedInt { bits: 8 }),
        HirType::U16 => Some(Abi64Encoding::UnsignedInt { bits: 16 }),
        HirType::U32 => Some(Abi64Encoding::UnsignedInt { bits: 32 }),
        HirType::U64 => Some(Abi64Encoding::UnsignedInt { bits: 64 }),

        // The bit pattern, not a numeric conversion: `f32` is extended to
        // `f64` first, and every finite `f32` round-trips exactly through it.
        HirType::F32 => Some(Abi64Encoding::FloatBits { bits: 32 }),
        HirType::F64 => Some(Abi64Encoding::FloatBits { bits: 64 }),

        // A handle class is `i64` however it is wrapped, never an address.
        HirType::HeapOwned(inner) | HirType::HeapShared(inner) | HirType::Borrow(inner)
            if cg.mcg.type_mapper.wraps_handle_class(inner) =>
        {
            Some(Abi64Encoding::SignedInt { bits: 64 })
        }
        HirType::ArenaRef(inner, _) if cg.mcg.type_mapper.wraps_handle_class(inner) => {
            Some(Abi64Encoding::SignedInt { bits: 64 })
        }

        // One machine word each; the ownership discipline is settled elsewhere.
        HirType::HeapOwned(_)
        | HirType::HeapShared(_)
        | HirType::HeapWeak(_)
        | HirType::ArenaRef(..)
        | HirType::Borrow(_)
        | HirType::String
        | HirType::Ptr(_) => Some(Abi64Encoding::Pointer),

        // Same predicate as the wrapped rows, so bare and wrapped handles agree;
        // every other user type is a composite and takes the box.
        HirType::User(_) => Some(if cg.mcg.type_mapper.wraps_handle_class(ty) {
            Abi64Encoding::SignedInt { bits: 64 }
        } else {
            Abi64Encoding::Boxed
        }),
        // A trait object is a plain address, never a handle.
        HirType::TraitObject { .. } => Some(Abi64Encoding::Boxed),
        HirType::Tuple(_) | HirType::Array { .. } => Some(Abi64Encoding::Boxed),

        // Refused upstream by E0729; named rather than swept into a wildcard so
        // the refusal stays a decision.
        HirType::Function(_)
        | HirType::Future(_)
        | HirType::Nullable(_)
        | HirType::Range(_)
        | HirType::Vec { .. }
        | HirType::TypeParam(_)
        | HirType::Error => None,
    }
}

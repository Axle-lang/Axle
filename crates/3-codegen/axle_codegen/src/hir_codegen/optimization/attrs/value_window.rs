//! `range` on a bounded integer parameter or result — lowering only.
//!
//! The decision is sema's: `hir_analyses::window_claims` stamps a window on a
//! parameter ([`axle_hir::ParamAbiAttrs::window`]) and on a result
//! ([`axle_hir::HirFunction::result_window`]) only where every caller and every
//! return was held to it. This module reads the stamp and answers the kernel's
//! [`ValueRange`], or nothing. A wrong range is `poison`, so each gate below only
//! ever answers `None` for the doubtful case.
//!
//! Two things sema cannot see are asked here, because they are properties of the
//! build and of the emitted slot rather than of the program: whether the
//! definition is private to the module being built (a relocatable blob, or an
//! owned body of a split build, is called through a declaration this unit does
//! not control), and whether the slot LLVM lowered is an integer of the window's
//! width.
//!
//! A hand-built function the stamp was written on is still held to the linkage
//! gate and to the entry, export and native exclusions, so the attribute never
//! lands on a symbol something outside the module reaches.

use axle_hir::{HirFunction, SlotWindow};

use axle_codegen_llvm_kernel::annotate::ValueRange;

use super::call_conv;
use crate::hir_codegen::{read, ProgramCodegen};

/// Whether a definition may state a window to LLVM at all.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::hir_codegen) enum WindowClaim {
    /// The body is private to the module and nothing outside the program calls it.
    Stated,
    /// Something outside the module can reach the symbol, so no window is stated.
    Withheld,
}

impl WindowClaim {
    /// The claim `f`'s definition may make: private linkage, and not the entry
    /// point, an `extern "C"` export or a native binding.
    pub(in crate::hir_codegen) fn of(cg: &ProgramCodegen<'_, '_>, f: &HirFunction) -> Self {
        let reached_from_outside =
            read::function::is_native(f) || read::function::c_export(f) || f.is_program_entry();
        match call_conv::has_internal_linkage(cg, f) && !reached_from_outside {
            true => WindowClaim::Stated,
            false => WindowClaim::Withheld,
        }
    }

    /// The kernel range of `window`, or `None` when the claim is withheld or the
    /// window is one LLVM states nothing for (the whole type, or reversed).
    fn range_of(self, window: SlotWindow) -> Option<ValueRange> {
        match self {
            WindowClaim::Stated => ValueRange::of(window.kind, window.window.lo, window.window.hi),
            WindowClaim::Withheld => None,
        }
    }
}

/// The `range` a parameter earns from the window sema stamped on it (read through
/// [`read::parameter::entry_window`]), stated when the LLVM slot is an integer
/// `slot_bits` wide that matches the window's width.
///
/// `slot_bits` is `None` for a slot that is not an integer — a pointer, an
/// aggregate, a float — where LLVM rejects the attribute.
pub(in crate::hir_codegen) fn entry_range(
    window: Option<SlotWindow>,
    claim: WindowClaim,
    slot_bits: Option<u32>,
) -> Option<ValueRange> {
    let range = claim.range_of(window?)?;
    match slot_bits {
        Some(bits) if bits == range.bits().bits() => Some(range),
        Some(_) | None => None,
    }
}

/// The `range` a result earns from the window sema stamped on the function (read
/// through [`read::function::result_window`]).
pub(in crate::hir_codegen) fn result_range(
    window: Option<SlotWindow>,
    claim: WindowClaim,
) -> Option<ValueRange> {
    claim.range_of(window?)
}

#[cfg(test)]
mod tests {
    use axle_common::IntKind;
    use axle_hir::BoundedWindow;

    use super::*;

    const I32_BITS: u32 = 32;

    fn window(kind: IntKind, lo: i128, hi: i128) -> SlotWindow {
        SlotWindow {
            kind,
            window: BoundedWindow { lo, hi },
        }
    }

    #[test]
    fn test_entry_range_states_the_stamped_window_on_a_matching_slot() {
        let p = Some(window(IntKind::I32, 0, 27));
        assert_eq!(
            entry_range(p, WindowClaim::Stated, Some(I32_BITS)),
            ValueRange::of(IntKind::I32, 0, 27)
        );
    }

    #[test]
    fn test_entry_range_withheld_claim_states_nothing() {
        let p = Some(window(IntKind::I32, 0, 27));
        assert_eq!(entry_range(p, WindowClaim::Withheld, Some(I32_BITS)), None);
    }

    #[test]
    fn test_entry_range_unstamped_parameter_states_nothing() {
        let p = None;
        assert_eq!(entry_range(p, WindowClaim::Stated, Some(I32_BITS)), None);
    }

    /// A window stamped on a slot LLVM lowered to a pointer, or to another
    /// width, is dropped rather than printed: the verifier rejects both.
    #[test]
    fn test_entry_range_refuses_a_slot_that_is_not_an_integer_of_its_width() {
        let p = Some(window(IntKind::I32, 0, 27));
        assert_eq!(entry_range(p, WindowClaim::Stated, None), None);
        assert_eq!(entry_range(p, WindowClaim::Stated, Some(64)), None);
    }

    #[test]
    fn test_result_range_states_the_stamped_window() {
        let f = Some(window(IntKind::U8, 1, 255));
        assert_eq!(
            result_range(f, WindowClaim::Stated),
            ValueRange::of(IntKind::U8, 1, 255)
        );
        assert_eq!(result_range(f, WindowClaim::Withheld), None);
    }

    #[test]
    fn test_result_range_unstamped_function_states_nothing() {
        assert_eq!(result_range(None, WindowClaim::Stated), None);
    }

    /// The whole type is the full set, which LLVM rejects and which states
    /// nothing, so the stamp is true and the attribute is not printed.
    #[test]
    fn test_result_range_over_the_whole_type_states_nothing() {
        let f = Some(window(IntKind::I8, -128, 127));
        assert_eq!(result_range(f, WindowClaim::Stated), None);
    }
}

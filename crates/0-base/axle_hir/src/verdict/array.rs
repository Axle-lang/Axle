//! How an array buffer is materialised, and how it is released.
//!
//! Destined for the array-construction expressions and the array-release
//! statements; written by `axle_sema`'s allocation routing and drop insertion,
//! read by codegen's array lowering.

use serde::{Deserialize, Serialize};

use crate::program::HirAllocStrategy;

/// Everything codegen needs to materialise an array buffer: where it lives,
/// whether it carries the length prefix, and how its contents are produced.
///
/// Grouped because the three answers are decided together and travel together
/// (CONV-014), and because keeping them as independent flags makes contradictory
/// states representable — "leave it uninitialised" and "fill it with this byte"
/// are both expressible at once, and nothing rejects the combination.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct ArrayInitPlan {
    /// Which allocation tier backs the buffer.
    pub tier: HirAllocStrategy,
    /// Whether the buffer carries the `[capacity | length]` prefix.
    pub header: ArrayHeader,
    /// How the initial contents are produced.
    pub fill: ArrayFill,
}

/// Whether an array buffer carries the length prefix that the dynamic-array
/// contract reads and frees against.
///
/// # Which way "conservative" runs
///
/// Neither value is safe in general: both errors corrupt. [`ArrayHeader::Headerless`]
/// is the default because it describes an inline buffer, the shape a fresh
/// literal has before anything routes it into a dynamic-array slot — and the
/// routing step is what sets the prefix.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum ArrayHeader {
    /// No prefix: the allocation base and the element base are the same address.
    /// The default.
    #[default]
    Headerless,
    /// The `[capacity | length]` prefix sits before the elements, so the
    /// allocation base is the element base minus the header size, and a bounds
    /// check may read the length from it.
    Prefixed,
}

/// How an array buffer's initial contents come about.
///
/// The variants are mutually exclusive by construction, which is the point: a
/// buffer is either not filled, or filled one way. Three orthogonal flags admit
/// "uninitialised **and** memset", which means nothing and which nothing rejects.
///
/// # Which way "conservative" runs
///
/// [`ArrayFill::ElementLoop`] writes every slot from the source value. It
/// protects against a read of a slot nothing wrote, and it costs a loop where a
/// cheaper form might do. [`ArrayFill::Uninitialised`] is the only variant that
/// leaves memory undefined, and it is sound only under a proof that every slot
/// is overwritten before any read.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum ArrayFill {
    /// Each slot is written from the source value by an emitted loop. The
    /// default: correct for any element type, optimal for none.
    #[default]
    ElementLoop,
    /// Nothing is written: every slot is proven overwritten before any read, so
    /// the allocation may be the uninitialising one.
    Uninitialised,
    /// A single `memset` of the given byte — the source value is a constant that
    /// replicates byte for byte across the element.
    MemsetByte(u8),
    /// The allocation tier already returns zeroed memory and the source value is
    /// zero, so nothing is emitted after it.
    ZeroedByAllocator,
    /// The buffer is zeroed explicitly because its elements carry a per-slot
    /// teardown: an unwritten slot must read as null so the teardown walk skips
    /// it rather than releasing a garbage pointer.
    ZeroedForElementTeardown,
}

impl ArrayFill {
    /// Whether any fill code is emitted after the allocation.
    pub fn emits_fill(self) -> bool {
        match self {
            ArrayFill::Uninitialised | ArrayFill::ZeroedByAllocator => false,
            ArrayFill::ElementLoop
            | ArrayFill::MemsetByte(_)
            | ArrayFill::ZeroedForElementTeardown => true,
        }
    }
}

/// How an array buffer is released at the end of its owner's scope.
///
/// The base address and the release call are one decision, not two: freeing the
/// element base of a prefixed buffer leaks the prefix and confuses the
/// allocator, and offsetting the base of a headerless one frees an address the
/// allocator never handed out — heap corruption. Naming the four real
/// combinations makes the pair inseparable.
///
/// # Which way "conservative" runs
///
/// [`ArrayFreePlan::LibcFlat`] frees exactly the address the ordinary allocator
/// returned. It is correct for the plain headerless buffer, which is the shape a
/// buffer has before anything gives it a prefix or a huge tier; a buffer that
/// acquires either gets its plan rewritten at the same moment.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum ArrayFreePlan {
    /// Free the element pointer through the ordinary allocator — a headerless
    /// buffer. The default.
    #[default]
    LibcFlat,
    /// Free the element pointer minus the header size through the ordinary
    /// allocator — a prefixed buffer.
    LibcPrefixed,
    /// Unmap a headerless huge-tier buffer, which needs its exact original size.
    HugeFlat { size: u64 },
    /// Unmap a prefixed huge-tier buffer: the base steps back over the header
    /// and `size` covers it.
    HugePrefixed { size: u64 },
    /// Nothing is released here: the buffer was promoted onto the frame or into
    /// an arena, and is reclaimed with it.
    ///
    /// Making this explicit is what lets a later pass read "this buffer is not
    /// freed, deliberately" off the node instead of having to prove the absence
    /// of a release statement somewhere else.
    ReclaimedByFrame,
}

impl ArrayFreePlan {
    /// Whether the release address steps back over the `[capacity | length]`
    /// prefix.
    pub fn base_steps_over_header(self) -> bool {
        match self {
            ArrayFreePlan::LibcPrefixed | ArrayFreePlan::HugePrefixed { .. } => true,
            ArrayFreePlan::LibcFlat
            | ArrayFreePlan::HugeFlat { .. }
            | ArrayFreePlan::ReclaimedByFrame => false,
        }
    }

    /// The exact byte size a huge-tier unmap needs, or `None` for a plan that
    /// releases through the ordinary allocator or releases nothing.
    pub fn unmap_size(self) -> Option<u64> {
        match self {
            ArrayFreePlan::HugeFlat { size } | ArrayFreePlan::HugePrefixed { size } => Some(size),
            ArrayFreePlan::LibcFlat
            | ArrayFreePlan::LibcPrefixed
            | ArrayFreePlan::ReclaimedByFrame => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_array_init_plan_default_is_headerless_and_fully_written() {
        let p = ArrayInitPlan::default();
        assert_eq!(p.header, ArrayHeader::Headerless);
        assert_eq!(p.fill, ArrayFill::ElementLoop);
        assert!(p.fill.emits_fill());
    }

    #[test]
    fn test_array_fill_only_the_two_no_op_forms_emit_nothing() {
        // The failure the enum removes: "uninitialised" and "memset b" held at
        // once by two independent flags.
        assert!(!ArrayFill::Uninitialised.emits_fill());
        assert!(!ArrayFill::ZeroedByAllocator.emits_fill());
        assert!(ArrayFill::MemsetByte(0).emits_fill());
        assert!(ArrayFill::ZeroedForElementTeardown.emits_fill());
    }

    #[test]
    fn test_array_free_plan_default_frees_the_pointer_it_was_given() {
        let p = ArrayFreePlan::default();
        assert_eq!(p, ArrayFreePlan::LibcFlat);
        assert!(!p.base_steps_over_header());
        assert_eq!(p.unmap_size(), None);
    }

    #[test]
    fn test_array_free_plan_pairs_the_base_with_the_release_call() {
        // Offsetting a headerless base corrupts the heap; not offsetting a
        // prefixed one leaks the prefix. The pair is one decision.
        assert!(ArrayFreePlan::LibcPrefixed.base_steps_over_header());
        assert!(ArrayFreePlan::HugePrefixed { size: 64 }.base_steps_over_header());
        assert!(!ArrayFreePlan::HugeFlat { size: 64 }.base_steps_over_header());
        assert_eq!(ArrayFreePlan::HugeFlat { size: 64 }.unmap_size(), Some(64));
        assert_eq!(ArrayFreePlan::ReclaimedByFrame.unmap_size(), None);
    }

    #[test]
    fn test_array_plans_round_trip_through_bincode() {
        let cfg = bincode::config::standard();
        let plan = ArrayInitPlan {
            tier: HirAllocStrategy::default(),
            header: ArrayHeader::Prefixed,
            fill: ArrayFill::MemsetByte(7),
        };
        let bytes = bincode::serde::encode_to_vec(plan, cfg).expect("encode");
        let (back, _): (ArrayInitPlan, usize) =
            bincode::serde::decode_from_slice(&bytes, cfg).expect("decode");
        assert_eq!(back, plan);

        let free = ArrayFreePlan::HugePrefixed { size: 1 << 20 };
        let bytes = bincode::serde::encode_to_vec(free, cfg).expect("encode");
        let (back, _): (ArrayFreePlan, usize) =
            bincode::serde::decode_from_slice(&bytes, cfg).expect("decode");
        assert_eq!(back, free);
    }
}

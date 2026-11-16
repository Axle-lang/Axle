//! Datalayout-driven ABI size / alignment queries.
//!
//! The "how big / how aligned is this type on the target" plumbing a
//! back-end repeats at every site that needs a concrete `align N` /
//! `dereferenceable(N)` / allocation size. Wraps inkwell's
//! [`TargetData`] (built once from a module's datalayout string) behind
//! size / alignment accessors so `axle_codegen` never hand-rolls
//! `TargetData::create` at each call site.
//!
//! Pure inkwell mechanism — references no Axle domain type (R-09): the one
//! vocabulary it reads, a byte order, is `axle_common::word`'s mechanism
//! half. It stays reusable and testable apart from Axle's semantics.

use inkwell::targets::{ByteOrdering, TargetData};

use axle_common::word::ByteOrder;

use crate::builder::sealed::Wraps;
use crate::builder::{Repr, StructRepr};

/// ABI layout oracle for one target datalayout. Construct it from a
/// module's datalayout string (`module.get_data_layout()`), then query
/// concrete byte sizes / alignments off it.
pub struct AbiLayout {
    target_data: TargetData,
}

impl AbiLayout {
    /// Build the oracle from a datalayout string.
    pub fn from_data_layout(layout: &str) -> Self {
        Self {
            target_data: TargetData::create(layout),
        }
    }

    /// ABI alignment of `ty` in bytes — the alignment the target ABI
    /// gives an allocation of this type. Always a lower bound on the
    /// real alignment of a pointer the allocators hand back, so it is a
    /// sound operand for an `align N` on a load/store/memcpy.
    pub fn abi_alignment<'ctx>(&self, ty: impl Into<Repr<'ctx>>) -> u32 {
        self.target_data.get_abi_alignment(&ty.into().llvm())
    }

    /// ABI-padded byte size of `ty` — the number of bytes an allocation
    /// of this type occupies (matching what the allocators reserve), so
    /// it is a sound operand for a `dereferenceable(N)` on a pointer to
    /// a fully-allocated value of this type.
    pub fn abi_size<'ctx>(&self, ty: impl Into<Repr<'ctx>>) -> u64 {
        self.target_data.get_abi_size(&ty.into().llvm())
    }

    /// The order the target lays an integer's bytes out in memory.
    pub fn byte_order(&self) -> ByteOrder {
        match self.target_data.get_byte_ordering() {
            ByteOrdering::BigEndian => ByteOrder::Big,
            ByteOrdering::LittleEndian => ByteOrder::Little,
        }
    }

    /// Byte offset of struct element `idx` within `st`, or `None` when
    /// `idx` is out of range for the struct.
    pub fn offset_of_element(&self, st: StructRepr<'_>, idx: u32) -> Option<u64> {
        // Checked here: the engine below computes `count - 1` unsigned, which
        // wraps for a struct with no field.
        if idx >= st.llvm().count_fields() {
            return None;
        }
        self.target_data.offset_of_element(&st.llvm(), idx)
    }
}

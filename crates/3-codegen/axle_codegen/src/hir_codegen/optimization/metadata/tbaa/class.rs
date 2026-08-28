//! TBAA alias classification — the LLVM-facing half.
//!
//! The partition itself is [`axle_hir::AliasClass`], produced by
//! `HirType::alias_class` (a value) and `HirType::single_slot_alias_class` (one
//! physical struct field). Codegen does not classify: a TBAA tag is a claim
//! that two accesses never alias, LLVM reorders on it, and a wrong class is a
//! miscompile with no diagnostic — so the partition is a semantic fact and
//! belongs to sema (CONV-001). It used to live here as a `fn(&HirType) -> Self`
//! with a `_ => Unknown` arm, which meant a new pointer-shaped `HirType`
//! variant would join the "aliases everything" bucket silently.
//!
//! What remains here is the only genuinely LLVM-side part: the identifier each
//! class carries in the emitted metadata tree.

use axle_common::abi::llvm_md;
use axle_hir::AliasClass;

/// The metadata-node identifier for an alias class — the string LLVM's TBAA
/// tree is keyed by.
pub(super) fn leaf_label(class: AliasClass) -> &'static str {
    match class {
        AliasClass::I8 => llvm_md::TBAA_LEAF_I8,
        AliasClass::I16 => llvm_md::TBAA_LEAF_I16,
        AliasClass::I32 => llvm_md::TBAA_LEAF_I32,
        AliasClass::I64 => llvm_md::TBAA_LEAF_I64,
        AliasClass::F32 => llvm_md::TBAA_LEAF_F32,
        AliasClass::F64 => llvm_md::TBAA_LEAF_F64,
        AliasClass::Bool => llvm_md::TBAA_LEAF_BOOL,
        AliasClass::Char => llvm_md::TBAA_LEAF_CHAR,
        AliasClass::Ptr => llvm_md::TBAA_LEAF_PTR,
        AliasClass::Unknown => llvm_md::TBAA_LEAF_UNKNOWN,
    }
}

/// One physical field of a struct laid out for its struct-path TBAA
/// descriptor: its single-slot alias class and its exact byte offset.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct FieldDesc {
    pub(super) leaf: AliasClass,
    pub(super) offset: u64,
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every class must map to a distinct identifier: two classes sharing a
    /// label would collapse into one node in the tree and silently forfeit the
    /// disjointness they exist to assert.
    #[test]
    fn test_leaf_label_is_injective_over_the_alias_classes() {
        let classes = [
            AliasClass::I8,
            AliasClass::I16,
            AliasClass::I32,
            AliasClass::I64,
            AliasClass::F32,
            AliasClass::F64,
            AliasClass::Bool,
            AliasClass::Char,
            AliasClass::Ptr,
            AliasClass::Unknown,
        ];
        let mut seen: Vec<&'static str> = classes.iter().map(|&c| leaf_label(c)).collect();
        seen.sort_unstable();
        let before = seen.len();
        seen.dedup();
        assert_eq!(before, seen.len(), "two alias classes share a TBAA label");
    }
}

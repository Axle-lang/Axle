//! Fixture: the shape that shipped — a metadata node label keyed on an
//! id that only means something inside one compilation.

/// Node-label string for a user type's struct-path TBAA descriptor.
pub fn ll_tbaa_struct_node(id: u32) -> String {
    format!("{}.{}", axle_common::abi::llvm_md::TBAA_STRUCT_PREFIX, id)
}

//! Fixture: the factory is correct here; the second producer is not.

/// Node-label string for a user type's struct-path TBAA descriptor.
pub fn ll_tbaa_struct_node(name: &str) -> String {
    format!("{}.{}", axle_common::abi::llvm_md::TBAA_STRUCT_PREFIX, name)
}

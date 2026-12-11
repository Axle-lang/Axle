//! Fixture: the id-keyed factory again, with the signature broken across
//! lines the way rustfmt breaks one that has outgrown its width.
//!
//! A gate that reads a signature must be independent of where the formatter
//! chose to break it — otherwise adding one parameter is enough to make the
//! shape it forbids unmatchable.

/// Node-label string for a user type's struct-path TBAA descriptor.
pub fn ll_tbaa_struct_node(
    id: u32,
    parent: &str,
) -> String {
    format!(
        "{}.{}.{}",
        axle_common::abi::llvm_md::TBAA_STRUCT_PREFIX,
        parent,
        id
    )
}

//! Fixture: a name-keyed factory, and the one place the prefix is spelled.

/// Node-label string for a user type's struct-path TBAA descriptor.
///
/// Takes the type's declared name, since an id is minted per compilation
/// and this label outlives one.
pub fn ll_tbaa_struct_node(name: &str) -> String {
    format!("{}.{}", axle_common::abi::llvm_md::TBAA_STRUCT_PREFIX, name)
}

/// A neighbouring factory that legitimately takes an id — it names an
/// LLVM *value*, not a metadata node, so it never crosses a merge.
pub fn ll_unknown_global_label(id: u32) -> String {
    format!("global.unknown.{}", id)
}

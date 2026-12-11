//! Fixture: a second place that mints a TBAA label, so the factory is no
//! longer the one decision.

fn label_for(name: &str) -> String {
    format!("{}.{}", axle_common::abi::llvm_md::TBAA_STRUCT_PREFIX, name)
}

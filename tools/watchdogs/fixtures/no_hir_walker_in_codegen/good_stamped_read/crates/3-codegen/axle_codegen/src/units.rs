//! The accepted shape: a predicate over stamped scalar fields, listed in the
//! gate's ALLOWLIST beside the fields it reads.

/// Reads `is_native` / `is_template_body`, both stamped by sema. Derives
/// nothing from the declaration's shape.
fn emits_a_body(f: &axle_hir::HirFunction) -> bool {
    !f.is_native && !f.is_template_body
}

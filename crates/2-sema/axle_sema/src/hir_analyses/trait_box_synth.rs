//! Primitive→trait box dispatch rows — materialise one
//! `trait_dispatch_rows[(trait, box_class)]` entry per synthesised coercion box.
//!
//! Sema's call-argument coercion
//! ([`crate::hir_builder::expr::dispatch::calls::trait_box`]) wraps a
//! primitive flowing into a trait-typed slot in a one-field box class so it
//! carries the `__type_id` RTTI header codegen's trait dispatch loads off a
//! receiver pointer. That coercion records each box in
//! [`axle_hir::HirProgram::trait_box_rows`] (the box class, its primitive,
//! and the per-method unbox shims). It cannot fill the dispatch table at
//! coercion time: [`super::trait_dispatch_rows`] **clears and rebuilds**
//! `trait_dispatch_rows` from the concrete class set, which would drop any row
//! written earlier.
//!
//! Pipeline role: read-only over the synthesised boxes, write-only into
//! `trait_dispatch_rows`. Registered immediately after `trait_dispatch_rows` in
//! [`super::run_all`] so the class rows are already in place and the box
//! rows append onto a stable table. Idempotent — re-inserting the same key
//! overwrites with the identical row.

use axle_hir::HirProgram;

/// Append one `(trait, box_class) → [shim per method]` dispatch row per
/// recorded coercion box. Codegen reads these exactly like a class row:
/// the box's `__type_id` selects the row, `method_index` selects the shim.
pub(crate) fn run(program: &mut HirProgram) {
    for row in &program.trait_box_rows {
        program
            .trait_dispatch_rows
            .insert((row.trait_id, row.box_class), row.shims.clone());
    }
}

#[cfg(test)]
mod tests {
    use axle_hir::{FunctionId, HirType, TraitBoxRow, TypeId};

    use super::*;

    #[test]
    fn test_run_box_row_materialised_into_trait_dispatch_rows() {
        let mut p = HirProgram::new();
        let trait_id = TypeId::new(3);
        let box_class = TypeId::new(9);
        let shim = FunctionId::new(7);
        p.trait_box_rows.push(TraitBoxRow {
            trait_id,
            value_ty: HirType::I32,
            box_class,
            shims: vec![shim],
        });
        run(&mut p);
        assert_eq!(p.trait_dispatch_rows[&(trait_id, box_class)], vec![shim]);
    }

    #[test]
    fn test_run_no_boxes_leaves_table_empty() {
        let mut p = HirProgram::new();
        run(&mut p);
        assert!(p.trait_dispatch_rows.is_empty());
    }
}

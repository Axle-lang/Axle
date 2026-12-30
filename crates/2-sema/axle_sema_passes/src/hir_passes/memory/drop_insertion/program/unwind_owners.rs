//! Who releases what a raising constructor abandons: the stamp on each
//! constructor, decided by the kernel from facts only this pass has.
//!
//! The receiver's retention is a fact of the call graph, solved before the
//! inliners; which fields the constructor may release is a fact of the field
//! plan, solved here after the last transform that reshapes a field store. The
//! verdict needs both, so it is stamped in the prologue, before the walk that
//! reads it to file the field releases.
//!
//! Entry: every function carrying its `receiver_retention`, and the field plan.
//! Exit: every constructor carries its `unwind_owner`; no other function does.

use axle_hir_core::ids::TypeId;
use axle_hir_core::verdict::{FieldSlot, HirFunctionKind};

use axle_hir::program::{base_chain_of, HirFunction, HirTypeDef};

use axle_sema_ownership::decide::{decide_unwind, ConstructorRaising};

use crate::hir_passes::memory::drop_insertion::fields::field_plan::FieldPlan;

/// The fields a constructor of `class` may have to release, the ones of its base classes
/// first: `super(..)` completes with those written.
fn written_once_built(
    class: TypeId,
    types: &[(TypeId, HirTypeDef)],
    plan: &FieldPlan,
) -> Vec<FieldSlot> {
    let from_the_root = base_chain_of(types, class).into_iter().rev();
    from_the_root
        .flat_map(|declaring| plan.fields_released_on_raise(declaring))
        .collect()
}

/// Stamp the raising-path owner of every constructor in `functions`.
///
/// A body this pass does not walk (`carried_body`, rebuilt from a generic
/// stdlib class) files no field release, so it names no field: the block is
/// still released by its allocation, as its own compilation decided.
pub(in super::super) fn stamp(
    functions: &mut [HirFunction],
    types: &[(TypeId, HirTypeDef)],
    plan: &FieldPlan,
) {
    for f in functions.iter_mut() {
        let HirFunctionKind::Constructor { class, .. } = f.kind else {
            continue;
        };
        let sole_fields = match f.carried_body {
            true => Vec::new(),
            false => written_once_built(class, types, plan),
        };
        let raising = ConstructorRaising::MayRaise {
            receiver: f.receiver_retention,
            sole_fields,
        };
        f.set_unwind_owner(decide_unwind(&raising));
    }
}

//! The pass entry: builds the whole-program indexes the retargeting walk reads,
//! then runs [`Lower`] over every rewritable function.
//!
//! **Entry**: a program whose accessor shapes are stamped and whose dataflow
//! bridge (`discharged_faults`) is published. **Exit**: dischargeable bounded
//! reads and statement-context writes replaced by their raw accesses; the
//! published bridge is left untouched for any later reader.

use axle_hir::HirProgram;

use axle_sema_kernel::relational::Dbc;

use super::lower::{Lower, ProgramIndexes};
use crate::hir_analyses::relational::dataflow::nonneg::nonneg_locals;
use crate::hir_analyses::relational::fault::interproc_fault::{entry_facts, receiver_meta};

/// Entry point: retarget every dischargeable bounded-read idiom in `program`.
pub(crate) fn run(program: &mut HirProgram) {
    let Some(indexes) = ProgramIndexes::of(program) else {
        return;
    };
    let entry_by_function = entry_facts(program);
    let recv_meta_by_function = receiver_meta(program);
    let no_entry_facts = Dbc::new();

    let mut ids = program.take_node_id_allocator();
    for f in program.iter_rewritable_functions_mut() {
        // The stamped non-negatives (`index_signedness`) unioned with the richer
        // recomputed set — the same lower-bound witness the relational solve
        // builds, so the fault channels do not silently prove less than it does.
        let mut nonneg = f.nonneg_locals.clone();
        nonneg.extend(nonneg_locals(&f.body));
        let mut lower = Lower {
            program: &indexes,
            nonneg: &nonneg,
            entry: entry_by_function.get(&f.id).unwrap_or(&no_entry_facts),
            recv_meta: recv_meta_by_function
                .get(&f.id)
                .map_or(&[][..], Vec::as_slice),
            ids: &mut ids,
        };
        lower.block(&mut f.body, &[]);
    }
    program.restore_node_id_allocator(ids);
}

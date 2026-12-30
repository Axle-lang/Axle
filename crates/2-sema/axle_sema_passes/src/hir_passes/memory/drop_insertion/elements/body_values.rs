//! What one body says of the values its arrays receive, learnt once and read each
//! time the element proof is asked about it.
//!
//! Entry: the body as the author wrote it. Exit: the results it awaits and the
//! parameters it alone may give away. A fixpoint over callees asks the proof several
//! times, and neither answer depends on a callee's verdict.

use axle_hir::program::HirFunction;

use axle_sema_facts::ownership::sole_use_params::SoleUseParams;

use crate::hir_analyses::memory::launch_result::{AwaitedValues, ResultProofs};

/// The values of one body an array may take over besides what it allocates.
pub(in super::super) struct BodyValues<'a> {
    /// Which awaited results the tasks handed over.
    pub(in super::super) awaited: AwaitedValues<'a>,
    /// The `own` parameters no run of the body names twice.
    pub(in super::super) own_params: SoleUseParams,
}

impl<'a> BodyValues<'a> {
    pub(in super::super) fn of(function: &HirFunction, results: ResultProofs<'a>) -> Self {
        Self {
            awaited: AwaitedValues::of(function, results),
            own_params: SoleUseParams::owned(function),
        }
    }
}

//! Which parameter slots the interprocedural proof is asked about.
//!
//! The proof reasons from the call sites this program holds, so it is worth
//! exactly their completeness. That question is the shared oracle's
//! ([`EnumeratedCalls`]): a final binary, no function value, no override, no
//! trait slot. This pass adds what its own reading does not cover:
//!
//! | Refused here | Why |
//! |---|---|
//! | no direct `Function` call names it | no site to prove it from |
//! | a method | the reading records `Function` targets only |
//! | exported to C | entered from outside the program |
//! | a carried stdlib body | its stamps are the stdlib build's |
//! | the parameter is written or address-taken | the slot may hold a value no caller passed |
//! | not a strong-refcounted type | nothing reads the stamp |
//!
//! Every refusal leaves the parameter `MaybeNull`, which costs a compare.
//!
//! Entry: the program and each function's reading. Exit: one flag per
//! parameter, in `program.functions` order.

use std::collections::HashSet;

use axle_hir_core::ids::FunctionId;

use axle_hir::program::HirProgram;

use axle_sema_facts::call::param_index::ParamRows;

use super::body_reading::BodyReading;
use crate::hir_analyses::enumerated_calls::EnumeratedCalls;

/// One flag per parameter: whether the proof is asked about that slot.
#[derive(Debug)]
pub(super) struct AskedSlots {
    rows: ParamRows,
}

impl AskedSlots {
    pub(super) fn of(program: &HirProgram, bodies: &[BodyReading]) -> Self {
        let enumerated = EnumeratedCalls::build(program);
        let called: HashSet<FunctionId> = bodies
            .iter()
            .flat_map(|body| body.calls.iter().map(|call| call.callee))
            .collect();
        let mut rows = ParamRows::new();
        for f in &program.functions {
            // Beyond the oracle's refusals, the reading covers only the
            // direct `Function` calls of a free function this program owns.
            let every_site_is_read = enumerated.complete(f.id)
                && called.contains(&f.id)
                && !f.c_export
                && !f.carried_body
                && f.receiver_param().is_none();
            let mut flags = vec![false; f.params.len()];
            if every_site_is_read {
                let written = f.body.binding_writes().params;
                for (flag, param) in flags.iter_mut().zip(&f.params) {
                    *flag = param.ty.is_strong_refcounted() && !written.contains(&param.id);
                }
            }
            rows.push(flags);
        }
        AskedSlots { rows }
    }

    /// The flags of every function, in `program.functions` order.
    pub(super) fn rows(&self) -> &ParamRows {
        &self.rows
    }
}

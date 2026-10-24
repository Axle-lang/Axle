//! The callees whose result is a buffer of scalars they built on the spot — a
//! result that provably reads none of its operands' storage.
//!
//! # Pipeline role
//!
//! Read at an exit by `walk::exit_retention::ExitRetention::locals_kept_by`, which
//! withholds every operand of a call whose result might name that operand's
//! storage. A buffer of scalars holds no pointer, so once it is also *new* it can
//! name nothing an operand owns, and the operands are free to be released.
//!
//! # Why the proof is the shape of the return
//!
//! Freshness by a local (`let b = malloc<i8>(n); … return b;`) is not enough: the
//! body may park `b` in a field of an operand before returning it, and the
//! operand's destructor then frees the buffer the caller was handed. Only a
//! return that **is** the allocation expression leaves no name to park. Each
//! return path and the tail must be one, or the callee is not in the set.
//!
//! Which way it errs: towards holding, so towards leaking. A builder that fills a
//! local and returns it stays withheld.

use std::collections::HashSet;

use axle_hir::{FunctionId, HirCallTarget, HirProgram};
use axle_hir_facts::ownership::retention::OwnershipFacts;

/// Every callee whose each return is a fresh scalar buffer.
#[derive(Default)]
pub(in super::super) struct FreshArrayProducers {
    callees: HashSet<FunctionId>,
}

impl FreshArrayProducers {
    /// The callees of `program` that qualify.
    pub(in super::super) fn of(program: &HirProgram) -> Self {
        Self {
            callees: program
                .functions
                .iter()
                .filter(|f| f.returns_only_new_scalar_buffers())
                .map(|f| f.id)
                .collect(),
        }
    }

    /// `true` when `target` resolves to a callee in the set. The facts table
    /// answers in raw ids, so the id is typed here, at the boundary.
    pub(in super::super) fn call_yields_fresh_array(
        &self,
        target: &HirCallTarget,
        facts: &OwnershipFacts,
    ) -> bool {
        facts
            .resolve(target)
            .is_some_and(|fid| self.callees.contains(&FunctionId::new(fid)))
    }
}

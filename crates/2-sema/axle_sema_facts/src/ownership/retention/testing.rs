//! [`OwnershipFacts`] built from bare tables, for unit tests that exercise a
//! resolver without a whole `HirProgram`.
//!
//! A child of `retention` so it fills the private tables directly; compiled
//! only for tests and the `testing` feature other crates' tests enable.

use axle_common::OwnershipKind;
use axle_hir_core::ids::FunctionId;
use axle_hir_core::ty::HirType;

use super::kept::ImplementerSet;
use super::OwnershipFacts;
use crate::ownership::param::keep::Keep;

impl OwnershipFacts {
    /// Build directly from the two core tables, every parameter typed as a
    /// scalar — where the declared rung is the keyword's alone. Machine flags and
    /// the store-away table default empty (their predicates then answer the
    /// no-record default, which for `store_away` is "no body was scanned", not
    /// "nothing escapes").
    pub fn from_tables(
        param_ownership: Vec<Vec<OwnershipKind>>,
        method_fids: Vec<Vec<FunctionId>>,
    ) -> Self {
        let typed = param_ownership
            .into_iter()
            .map(|params| params.into_iter().map(|own| (own, HirType::I64)).collect())
            .collect();
        Self::from_typed_tables(typed, method_fids)
    }

    /// [`Self::from_tables`] with each parameter's type, read through the
    /// same declared rung the whole-program build reads.
    pub fn from_typed_tables(
        params: Vec<Vec<(OwnershipKind, HirType)>>,
        method_fids: Vec<Vec<FunctionId>>,
    ) -> Self {
        let param_declared = params
            .iter()
            .map(|f| {
                f.iter()
                    .map(|(own, ty)| Keep::of_declaration(*own, ty))
                    .collect()
            })
            .collect();
        let param_ownership = params
            .into_iter()
            .map(|f| f.into_iter().map(|(own, _)| own).collect())
            .collect();
        Self {
            param_ownership,
            param_declared,
            method_fids,
            store_away: Vec::new(),
            machine_forms: Vec::new(),
            container_move: Vec::new(),
            value_types: Vec::new(),
            inert_value_types: Vec::new(),
            plain_value_types: Vec::new(),
            trait_rows: Default::default(),
            declarers: ImplementerSet::Closed,
            receivers: Vec::new(),
            results: Vec::new(),
        }
    }
}

//! The element-ownership proof asked of array parameters.
//!
//! [`super::elem_ownership`] reasons about bindings, and a parameter is not
//! one: its appearances read `Param(p)`. So the proof runs over a copy of the
//! body where every reading of the asked parameters is retargeted onto a fresh
//! binding admitted as a candidate — the same rewrite the walk gives a claimed
//! parameter before it releases it — and the bindings that survive name the
//! parameters back.
//!
//! The candidate rule is the one thing the parameter skips: it asks whether
//! this scope acquired the buffer, which for a parameter only the callers know.
//! For an `own` parameter that half is [`super::unique_array_params`]'s; a borrowed one
//! has none, since its caller keeps the array ([`super::lent_array_params`]).
//!
//! Entry: a body as the author wrote it. Exit: the asked parameters and locals
//! whose slots nothing but the binding reaches.

use std::collections::{HashMap, HashSet};

use axle_hir_core::ids::{FunctionId, LocalId, ParamId};

use axle_hir::build::ParamRename;
use axle_hir::program::HirFunction;

use crate::hir_passes::LocalMinter;

use super::appearance_modes::{OwnArgs, Returns};
use super::elem_ownership::ElementFacts;

/// One array parameter of one function, as a call names it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(in super::super) struct ArrayParamSlot {
    pub(super) function: FunctionId,
    pub(super) position: usize,
}

/// What survived one proof: the locals and the asked parameters.
pub(in super::super) struct SoleOwners {
    pub(in super::super) locals: HashSet<LocalId>,
    pub(in super::super) params: HashSet<ParamId>,
}

impl ElementFacts<'_, '_> {
    /// The proof over `f` with `params` standing as candidates, and
    /// `own_args` saying whether a hand-over to an `own` parameter departs.
    pub(in super::super) fn sole_owners_with_params(
        self,
        f: &HirFunction,
        params: &[ParamId],
        own_args: OwnArgs<'_>,
    ) -> SoleOwners {
        if params.is_empty() {
            return SoleOwners {
                locals: self.owners(f, Returns::Keep, &HashSet::new(), own_args),
                params: HashSet::new(),
            };
        }
        let mut minter = LocalMinter::for_function(f);
        let stand_ins: HashMap<ParamId, LocalId> = params
            .iter()
            .filter_map(|id| f.params.iter().find(|p| p.id == *id))
            .map(|p| {
                let local = minter.fresh(|_| p.name.clone(), p.ty.clone(), f.span);
                (p.id, local)
            })
            .collect();
        let seeded: HashSet<LocalId> = stand_ins.values().copied().collect();
        let mut seeded_body = f.clone();
        ParamRename {
            onto: &stand_ins,
            receiver: None,
        }
        .apply(&mut seeded_body.body);
        let mut locals = self.owners(&seeded_body, Returns::Keep, &seeded, own_args);
        let params = stand_ins
            .iter()
            .filter(|(_, local)| locals.contains(*local))
            .map(|(param, _)| *param)
            .collect();
        locals.retain(|local| !seeded.contains(local));
        SoleOwners { locals, params }
    }
}

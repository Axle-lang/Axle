//! `OwnershipFacts` — the single source for "how does this callee treat
//! its argument", built once from the program and read by every pass that
//! reasons about argument ownership.
//!
//! Three passes historically re-derived the same two facts — (1) a call
//! target → `FunctionId` resolution, (2) a per-parameter ownership lookup
//! — independently: the escape / arena promoter (`hir_passes::escape`,
//! shared with `drop_insertion`), the FFI-string owner
//! (`hir_analyses::ffi_string_ownership`, a self-admitted clone), and the
//! E0501 move-into-slot check (`hir_checks::ownership::flow`). Divergence
//! between them mis-frees or leaks with no diagnostic. This type is that
//! resolution, once.
//!
//! It exposes the raw facts plus the named predicate *variants* each
//! consumer needs — the predicates genuinely differ (escape reads `own`
//! only; E0501 reads `own` OR a `container_move == Consumes` reclaim
//! stamp; the FFI-string owner adds a conservative "any method may retain"
//! rule at its own site), so the shared part is the tables + resolution,
//! not one merged verdict. Each variant is documented policy, not a hidden
//! second copy.

use axle_common::OwnershipKind;
use axle_hir::{HirCallTarget, HirProgram};

/// Per-callee argument-ownership facts, indexed by the small integer ids
/// so a per-function inner loop answers in O(1) without re-borrowing
/// `program.functions` / `program.types`.
pub(crate) struct OwnershipFacts {
    /// Parameter ownership by `FunctionId.0` → param index.
    param_ownership: Vec<Vec<OwnershipKind>>,
    /// Class method dispatch: `TypeId.0` → `MethodId.0` → `FunctionId.0`.
    method_fids: Vec<Vec<u32>>,
}

impl OwnershipFacts {
    /// Snapshot the program's callee argument-ownership facts once.
    pub(crate) fn build(program: &HirProgram) -> Self {
        let param_ownership = program
            .functions
            .iter()
            .map(|f| f.params.iter().map(|p| p.ownership).collect())
            .collect();
        let method_fids = program
            .types
            .iter()
            .map(|(_, def)| match def {
                axle_hir::HirTypeDef::Class { methods, .. } => {
                    methods.iter().map(|fid| fid.0).collect()
                }
                _ => Vec::new(),
            })
            .collect();
        Self {
            param_ownership,
            method_fids,
        }
    }

    /// Resolve a call target to its concrete `FunctionId.0`, or `None` for
    /// a target with no static `HirParameter` list (constructor / builtin
    /// / trait method / vector-builtin / lambda / import) — for those the
    /// conservative "retains" default applies at the predicate.
    pub(crate) fn resolve(&self, target: &HirCallTarget) -> Option<u32> {
        match target {
            HirCallTarget::Function(fid) => Some(fid.0),
            HirCallTarget::Method { class, method } => self
                .method_fids
                .get(class.0 as usize)
                .and_then(|m| m.get(method.0 as usize))
                .copied(),
            _ => None,
        }
    }

    /// `true` when the resolved callee keeps ownership of argument `i` past
    /// return — its parameter is `own` ([`OwnershipKind::retains_argument`]).
    /// An unresolved callee or out-of-range index is conservatively `true`.
    /// This is the escape / `drop_insertion` reading (`own` only); the
    /// FFI-string owner layers its method-conservatism policy on top at its
    /// own call site.
    pub(crate) fn retains_arg(&self, target: &HirCallTarget, i: usize) -> bool {
        let Some(fid) = self.resolve(target) else {
            return true;
        };
        match self
            .param_ownership
            .get(fid as usize)
            .and_then(|p| p.get(i))
        {
            Some(k) => k.retains_argument(),
            None => true,
        }
    }
}

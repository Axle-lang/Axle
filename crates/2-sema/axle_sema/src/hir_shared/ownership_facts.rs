//! `OwnershipFacts` — the single source for "how does this callee treat
//! its argument", built once from the program and read by every pass that
//! reasons about argument ownership.
//!
//! Every such pass needs the same two facts — (1) a call target →
//! `FunctionId` resolution, (2) a per-parameter `own` ownership lookup.
//! This type is that resolution, once, read by the escape / arena promoter
//! (`hir_passes::escape`, shared with `drop_insertion`) and the FFI-string
//! owner (`hir_analyses::ffi_string_ownership`). Divergence between those
//! mis-frees or leaks with no diagnostic.
//!
//! It carries the raw tables (`param_ownership`, `method_fids`,
//! `ctor_ownership`, `is_async`, `container_move`) plus the named predicate
//! *variants* each consumer needs — the predicates genuinely differ (escape
//! reads `own` **and** the `container_move` move-in edge, so a `HeapAlloc`
//! stored into an owned container stays heap-resident; the FFI-string owner
//! adds a conservative "any method may retain" rule at its own site), so the
//! shared part is the tables + resolution, not one merged verdict.
//!
//! The E0501 move-into-slot check (`hir_checks::ownership::flow`) reads the
//! same `container_move` stamp directly off `HirParameter` for its own
//! Constructor-aware resolution; the [`Self::moves_into_container`] predicate
//! here is the escape reader of that stamp (resolved through this type's
//! shared call-target resolution).

use axle_common::OwnershipKind;
use axle_hir::{ContainerMove, HirCallTarget, HirProgram};

/// Per-callee argument-ownership facts, indexed by the small integer ids
/// so a per-function inner loop answers in O(1) without re-borrowing
/// `program.functions` / `program.types`.
pub(crate) struct OwnershipFacts {
    /// Parameter ownership by `FunctionId.0` → param index.
    param_ownership: Vec<Vec<OwnershipKind>>,
    /// Class method dispatch: `TypeId.0` → `MethodId.0` → `FunctionId.0`.
    method_fids: Vec<Vec<u32>>,
    /// Constructor *value*-parameter ownership by `TypeId.0` → value-param
    /// index. The implicit `self` receiver (param 0) is peeled, so a
    /// `new Class(a, b)` allocation's `args[i]` maps to entry `[i]`.
    ctor_ownership: Vec<Vec<OwnershipKind>>,
    /// `is_async` by `FunctionId.0` — an async callee heap-frames every
    /// argument regardless of the declared convention.
    is_async: Vec<bool>,
    /// `container_move` disposition by `FunctionId.0` → param index. A
    /// `ContainerMove::Consumes` param moves its argument into an owned
    /// container slot (`string` / owned-class element), so the argument
    /// outlives the call inside the container — the escape reader keeps a
    /// `HeapAlloc` passed there heap-resident. Stamped by the reclaim
    /// rewrite (`hir_builder::stdlib_class::instantiate::element_ownership`).
    container_move: Vec<Vec<ContainerMove>>,
    /// `FunctionId.0` → param index → the callee writes this parameter into
    /// a location that outlives the call (a field, an array element, a
    /// global). Derived from the body by
    /// [`super::param_store_away`], because the declared convention does not
    /// answer it: a `borrowed` parameter stored into a field is retained in
    /// fact while declaring that it is not.
    store_away: Vec<Vec<bool>>,
}

impl OwnershipFacts {
    /// Build directly from the two core tables — for unit tests that
    /// exercise a resolver without a whole `HirProgram`. Constructors,
    /// async flags and the store-away table default empty (their predicates
    /// then answer the no-record default, which for `store_away` is "no
    /// body was scanned", not "nothing escapes").
    #[cfg(test)]
    pub(crate) fn from_tables(
        param_ownership: Vec<Vec<OwnershipKind>>,
        method_fids: Vec<Vec<u32>>,
    ) -> Self {
        Self {
            param_ownership,
            method_fids,
            store_away: Vec::new(),
            ctor_ownership: Vec::new(),
            is_async: Vec::new(),
            container_move: Vec::new(),
        }
    }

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
                axle_hir::HirTypeDef::Class { methods, .. }
                | axle_hir::HirTypeDef::Exception { methods, .. } => {
                    methods.iter().map(|fid| fid.0).collect()
                }
                _ => Vec::new(),
            })
            .collect();
        let mut ctor_ownership: Vec<Vec<OwnershipKind>> = vec![Vec::new(); program.types.len()];
        for f in &program.functions {
            if let axle_hir::HirFunctionKind::Constructor { class, .. } = f.kind {
                if let Some(slot) = ctor_ownership.get_mut(class.0 as usize) {
                    // Param 0 is the implicit `self` receiver; a
                    // `new Class(..)` allocation's value args start at 1.
                    *slot = f.params.iter().skip(1).map(|p| p.ownership).collect();
                }
            }
        }
        let is_async = program.functions.iter().map(|f| f.is_async).collect();
        let container_move = program
            .functions
            .iter()
            .map(|f| f.params.iter().map(|p| p.container_move).collect())
            .collect();
        Self {
            param_ownership,
            method_fids,
            ctor_ownership,
            is_async,
            container_move,
            store_away: super::param_store_away::build(program),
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
        // A parameter the callee parks in a field outlives the call whatever
        // its declared convention says, and the caller must not release it.
        // Read before the convention, because the convention would answer
        // `false` — the anti-conservative direction, a double free.
        if self
            .store_away
            .get(fid as usize)
            .and_then(|p| p.get(i))
            .copied()
            .unwrap_or(false)
        {
            return true;
        }
        match self
            .param_ownership
            .get(fid as usize)
            .and_then(|p| p.get(i))
        {
            Some(k) => k.retains_argument(),
            None => true,
        }
    }

    /// The escape-pass variant of [`Self::retains_arg`]: an `async` callee
    /// retains EVERY argument (moved into a heap coroutine frame the
    /// caller's `Future` owns, outliving the synchronous return). Strictly
    /// more conservative than [`Self::retains_arg`] — it can only widen the
    /// heap-resident set, never shrink it.
    pub(crate) fn retains_arg_async(&self, target: &HirCallTarget, i: usize) -> bool {
        if let Some(fid) = self.resolve(target) {
            if self.is_async.get(fid as usize).copied().unwrap_or(true) {
                return true;
            }
        }
        self.retains_arg(target, i)
    }

    /// `true` when argument `i` of the resolved callee is **moved into an
    /// owned container slot** (`container_move == Consumes`) — the reclaim
    /// rewrite stamped a `string` / owned-class element move-in. The
    /// argument is consumed and lives on inside the container past the call,
    /// so a `HeapAlloc` passed there must stay heap-resident: the escape
    /// pass reads this exactly as it reads [`Self::retains_arg_async`], to
    /// widen the heap-resident set. An unresolved callee is `false` — its
    /// conservative escape is already covered by `retains_arg`'s unknown
    /// default; only a resolved store-into-container adds an edge here.
    pub(crate) fn moves_into_container(&self, target: &HirCallTarget, i: usize) -> bool {
        let Some(fid) = self.resolve(target) else {
            return false;
        };
        matches!(
            self.container_move.get(fid as usize).and_then(|p| p.get(i)),
            Some(ContainerMove::Consumes)
        )
    }

    /// `true` when the constructor of `class` keeps ownership of value
    /// argument `i` past return (its value parameter is `own`). A class
    /// with no recorded constructor, or an out-of-range index, is `false`:
    /// the value is a `borrow` / inline aggregate child that may share the
    /// container's (arena/stack) lifetime — the mirror of [`Self::retains_arg`]
    /// for a `new Class(..)` allocation, which carries no static call target.
    pub(crate) fn ctor_retains_arg(&self, class: u32, i: usize) -> bool {
        self.ctor_ownership
            .get(class as usize)
            .and_then(|params| params.get(i))
            .map(|k| k.retains_argument())
            .unwrap_or(false)
    }
}

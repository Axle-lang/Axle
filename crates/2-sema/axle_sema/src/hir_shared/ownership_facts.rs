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

use crate::hir_shared::param_store_away;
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
    /// a location that outlives the call (a field, an array element, a slot
    /// reached through a pointer). Derived from the body by
    /// [`super::param_store_away`], because the declared convention does not
    /// answer it: a `borrowed` parameter stored into a field is retained in
    /// fact while declaring that it is not.
    store_away: Vec<Vec<bool>>,
    /// The constructor projection of [`Self::store_away`]: `TypeId.0` →
    /// value-param index, with the implicit `self` receiver peeled so it lines
    /// up with [`Self::ctor_ownership`] and with a `new Class(..)` node's
    /// `args`. A constructor is where a parameter is parked in a field most
    /// often of all, so leaving the ctor path on the declared convention alone
    /// would answer "not retained" for the commonest shape the body-derived
    /// table exists to catch.
    ctor_store_away: Vec<Vec<bool>>,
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
            ctor_store_away: Vec::new(),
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
        let store_away = param_store_away::build(program);
        let mut ctor_ownership: Vec<Vec<OwnershipKind>> = vec![Vec::new(); program.types.len()];
        let mut ctor_store_away: Vec<Vec<bool>> = vec![Vec::new(); program.types.len()];
        for (fid, f) in program.functions.iter().enumerate() {
            if let axle_hir::HirFunctionKind::Constructor { class, .. } = f.kind {
                if let Some(slot) = ctor_ownership.get_mut(class.0 as usize) {
                    // Param 0 is the implicit `self` receiver; a
                    // `new Class(..)` allocation's value args start at 1.
                    *slot = f.params.iter().skip(1).map(|p| p.ownership).collect();
                }
                if let (Some(slot), Some(stored)) = (
                    ctor_store_away.get_mut(class.0 as usize),
                    store_away.get(fid),
                ) {
                    *slot = stored.iter().skip(1).copied().collect();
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
            store_away,
            ctor_store_away,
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

    /// `true` when the constructor of `class` keeps value argument `i` past
    /// return — its value parameter is `own`, or its body parks the parameter
    /// somewhere that outlives the call. A class with no recorded constructor,
    /// or an out-of-range index, is `false`: the value is a `borrow` / inline
    /// aggregate child that may share the container's (arena/stack) lifetime —
    /// the mirror of [`Self::retains_arg`] for a `new Class(..)` allocation,
    /// which carries no static call target.
    ///
    /// The body-derived table is read first, and for the reason it is read
    /// first in [`Self::retains_arg`]: the convention would answer `false` for
    /// `constructor(xs : T[]) { this.data = xs; }`, tying the argument to the
    /// container's arena or promoting it onto the frame while the container's
    /// teardown still frees it. Answering `true` where nothing is retained
    /// costs one allocation kept on the heap; answering `false` where it is
    /// costs a double free or a dangling read.
    pub(crate) fn ctor_retains_arg(&self, class: u32, i: usize) -> bool {
        let stored = self
            .ctor_store_away
            .get(class as usize)
            .and_then(|params| params.get(i))
            .copied()
            .unwrap_or(false);
        stored
            || self
                .ctor_ownership
                .get(class as usize)
                .and_then(|params| params.get(i))
                .map(|k| k.retains_argument())
                .unwrap_or(false)
    }
}

#[cfg(test)]
mod tests {
    use super::OwnershipFacts;

    /// A constructor that parks a *borrowed* value parameter in a field
    /// retains it, whatever the convention says. Reading only
    /// `ctor_ownership` answers `false` here, and `false` is the direction
    /// that ties the argument to the container's arena — or promotes it onto
    /// the frame — while the container's teardown still frees it.
    #[test]
    fn test_ctor_retains_arg_reads_the_body_when_the_convention_says_borrowed() {
        let src = "class Holder {
    pub(file) data : i64[];

    constructor(xs : i64[]) {
        self.data = xs;
    }
}
fn main() : void {
    let buf : i64[] = malloc<i64>(2);
    let h = new Holder(buf);
}
";
        let hir = crate::tests::analyze_code(src).expect("the guard program must compile");
        let facts = OwnershipFacts::build(&hir);
        let holder = hir
            .types
            .iter()
            .find(|(_, def)| matches!(def, axle_hir::HirTypeDef::Class { name, .. } if name == "Holder"))
            .map(|(id, _)| id.0)
            .expect("the guard program declares `Holder`");
        assert!(
            facts.ctor_retains_arg(holder, 0),
            "`xs` is parked in `self.data`, so the constructor retains it"
        );
    }

    /// The other half of the same reading: a value parameter the constructor
    /// only reads is not retained, so an argument to it stays promotable.
    #[test]
    fn test_ctor_retains_arg_is_false_for_a_parameter_the_body_only_reads() {
        let src = "class Counter {
    n : i64;

    constructor(start : i64) {
        self.n = start + 1;
    }
}
fn main() : void {
    let c = new Counter(3);
}
";
        let hir = crate::tests::analyze_code(src).expect("the guard program must compile");
        let facts = OwnershipFacts::build(&hir);
        let counter = hir
            .types
            .iter()
            .find(|(_, def)| matches!(def, axle_hir::HirTypeDef::Class { name, .. } if name == "Counter"))
            .map(|(id, _)| id.0)
            .expect("the guard program declares `Counter`");
        assert!(!facts.ctor_retains_arg(counter, 0));
    }
}

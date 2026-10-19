//! `OwnershipFacts` — the single *definition* of "how does this callee treat
//! its argument", built from the program by each pass that reads it.
//!
//! Every such pass needs the same two facts — (1) a call target →
//! `FunctionId` resolution, (2) a per-parameter `own` ownership lookup.
//! This type is that resolution, read by the escape / arena promoter
//! (`hir_passes::escape`, shared with `drop_insertion`) and the FFI-string
//! owner (`hir_analyses::ffi_string_ownership`). Divergence between those
//! mis-frees or leaks with no diagnostic.
//!
//! One definition, one build per reader: a pass rebuilds it from the program
//! as that pass finds it, because the readers sit at different stages and the
//! rewrites between those stages (`upsert_idiom`, `materialize_temps`,
//! `drop_insertion`, `async_lowering`) leave a table built for an earlier
//! reader describing call sites that no longer exist.
//!
//! It carries the raw tables (`param_ownership`, `param_declared`,
//! `method_fids`, `is_async`, `container_move`) plus the named
//! predicate *variants* each consumer needs — the predicates genuinely differ
//! (escape reads `own` **and** the `container_move` move-in edge, so a
//! `HeapAlloc` stored into an owned container stays heap-resident; the
//! FFI-string owner adds a conservative "any method may retain" rule at its own
//! site), so the shared part is the tables + resolution, not one merged verdict.
//!
//! The move check (`hir_checks::ownership::flow`) reads
//! [`Self::consumes_arg`] / [`Self::allocation_ctor_args`], so the declaration
//! and the body are consulted once, here, rather than re-derived per check.
//! The [`Self::moves_into_container`] predicate stays the escape reader of the
//! `container_move` stamp.
//!
//! The constructor facts take the **allocation site**, not the class: a class
//! may declare several constructors, and only the one the site resolved to
//! ([`HirExpr::allocation_ctor_fid`]) says what happens to its arguments.

use axle_common::OwnershipKind;
use axle_hir::builtins::builtin_retains_arg;
use axle_hir::{ContainerMove, HirCallTarget, HirExpr, HirProgram, HirType, HirTypeDef, TypeId};

use crate::call::resolve::ALLOC_SELF_OFFSET;
use crate::ownership::param::keep::{Keep, StoredTypes};
use crate::ownership::param::store_away;

#[cfg(any(test, feature = "testing"))]
mod testing;

/// Per-callee argument-ownership facts, indexed by the small integer ids
/// so a per-function inner loop answers in O(1) without re-borrowing
/// `program.functions` / `program.types`.
pub struct OwnershipFacts {
    /// Parameter ownership by `FunctionId.0` → param index.
    param_ownership: Vec<Vec<OwnershipKind>>,
    /// The rung each parameter's declaration keeps its argument at, by
    /// `FunctionId.0` → param index ([`Keep::declared`]).
    param_declared: Vec<Vec<Keep>>,
    /// Class method dispatch: `TypeId.0` → `MethodId.0` → `FunctionId.0`.
    method_fids: Vec<Vec<u32>>,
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
    /// `FunctionId.0` → param index → the rung the callee keeps this parameter
    /// at once it outlives the call (a field, an array element, a slot reached
    /// through a pointer). Derived from the body by
    /// [`super::param::store_away`], because the declared convention does not
    /// answer it: a `borrowed` parameter stored into a field is retained in
    /// fact while declaring that it is not.
    store_away: Vec<Vec<Keep>>,
    /// `TypeId.0` → the id names a value type — a struct or an enum, copied
    /// into the slot it is stored in. The definition half of
    /// [`Keep::of_stored_type`], captured at build time because a later pass
    /// asks the rung of a *store site* long after the program is out of reach.
    value_types: Vec<bool>,
    /// …of those, the ones owning nothing, transitively.
    inert_value_types: Vec<bool>,
}

/// One value argument of a `new Class(..)` site, with what the constructor
/// that site runs does with it ([`OwnershipFacts::allocation_ctor_args`]).
#[derive(Debug, Clone, Copy)]
pub struct ConstructorArgument<'a> {
    /// The argument expression.
    pub value: &'a HirExpr,
    /// The rung the resolved constructor keeps the argument at.
    keep: Keep,
    /// Whether the resolved constructor **declared** this parameter `own` —
    /// the refusal side, which the body-derived rung cannot express.
    pub declared_own: bool,
}

impl ConstructorArgument<'_> {
    /// The constructor keeps the value past the call, so the caller must not
    /// release it.
    pub fn retains(self) -> bool {
        self.keep.retains()
    }

    /// The constructor takes the value: the caller's binding is dead once the
    /// call returns.
    pub fn consumes(self) -> bool {
        self.keep == Keep::Sole
    }
}

impl OwnershipFacts {
    /// Snapshot the program's callee argument-ownership facts once.
    pub fn build(program: &HirProgram) -> Self {
        let param_ownership = program
            .functions
            .iter()
            .map(|f| f.params.iter().map(|p| p.ownership).collect())
            .collect();
        let param_declared = program
            .functions
            .iter()
            .map(|f| f.params.iter().map(Keep::declared).collect())
            .collect();
        let method_fids = program
            .types
            .iter()
            .map(|(_, def)| match def {
                HirTypeDef::Class { methods, .. } | HirTypeDef::Exception { methods, .. } => {
                    methods.iter().map(|fid| fid.0).collect()
                }
                _ => Vec::new(),
            })
            .collect();
        let store_away = store_away::build(program);
        let is_async = program.functions.iter().map(|f| f.is_async).collect();
        let container_move = program
            .functions
            .iter()
            .map(|f| f.params.iter().map(|p| p.container_move).collect())
            .collect();
        let value_types = program
            .types
            .iter()
            .map(|(id, _)| program.is_value_type(*id))
            .collect();
        let inert_value_types = program
            .types
            .iter()
            .map(|(id, _)| program.is_inert_value_type(*id))
            .collect();
        Self {
            param_ownership,
            param_declared,
            method_fids,
            is_async,
            container_move,
            store_away,
            value_types,
            inert_value_types,
        }
    }

    /// Resolve a call target to its concrete `FunctionId.0`, or `None` for
    /// a target with no static `HirParameter` list (constructor / builtin
    /// / trait method / vector-builtin / lambda / import) — for those the
    /// conservative "retains" default applies at the predicate.
    pub fn resolve(&self, target: &HirCallTarget) -> Option<u32> {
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
    /// return — its parameter is `own` ([`OwnershipKind::retains_argument`]),
    /// **or** its body parks the argument beyond the call (the `store_away`
    /// table, read first, because the convention answers `false` there and
    /// that is the direction that double-frees). An unresolved callee or
    /// out-of-range index is conservatively `true`. Read by escape and
    /// `drop_insertion`; the FFI-string owner layers its
    /// method-conservatism policy on top at its own call site.
    pub fn retains_arg(&self, target: &HirCallTarget, i: usize) -> bool {
        // A builtin has no parameter list; its row declares whether it keeps
        // an argument.
        if let HirCallTarget::Builtin(id) = target {
            return builtin_retains_arg(*id);
        }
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
            .is_some_and(|keep| keep.retains())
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

    /// The rung the resolved callee keeps argument `i` at — the refinement
    /// [`Self::retains_arg`] collapses to a bit.
    ///
    /// [`Keep::Nothing`] when the call leaves the caller's binding alone,
    /// [`Keep::Retained`] when the callee keeps a hold without taking
    /// possession, [`Keep::Sole`] when it takes the value. Only the last makes
    /// the binding dead, which is the question a consumer of the boolean cannot
    /// ask and the reason the ladder exists.
    ///
    /// The two sources are **joined**, and the order [`Self::retains_arg`]
    /// reads them in is what makes that necessary rather than merely tidy: the
    /// body can raise the rung above what the signature declares — a `borrowed`
    /// parameter the body parks in a field still takes the value — and it must
    /// never lower it, because a `own` parameter transfers whatever the body
    /// then does with the value. Reading the body alone would let a store of a
    /// copied scalar (`Keep::Nothing`) erase a declared `own`. The two agree by
    /// construction — `keep_of(t, i).retains() == retains_arg(t, i)` for every
    /// target and index — so the rung adds a distinction without moving a
    /// single existing verdict.
    pub fn keep_of(&self, target: &HirCallTarget, i: usize) -> Keep {
        if let HirCallTarget::Builtin(id) = target {
            return Keep::of_builtin(*id);
        }
        let Some(fid) = self.resolve(target) else {
            return Keep::Retained;
        };
        let stored = self
            .store_away
            .get(fid as usize)
            .and_then(|p| p.get(i))
            .copied()
            .unwrap_or_default();
        let declared = self
            .param_declared
            .get(fid as usize)
            .and_then(|p| p.get(i))
            .copied()
            // No `HirParameter` list to read, so nothing is proven either way.
            // `Retained` and not `Sole`: it keeps the value alive, which is
            // what [`Self::retains_arg`] owes its callers, while consuming a
            // binding on a claim nothing supports rejects valid programs.
            .unwrap_or(Keep::Retained);
        stored.join(declared)
    }

    /// The escape-pass variant of [`Self::retains_arg`]: an `async` callee
    /// retains EVERY argument (moved into a heap coroutine frame the
    /// caller's `Future` owns, outliving the synchronous return). Strictly
    /// more conservative than [`Self::retains_arg`] — it can only widen the
    /// heap-resident set, never shrink it.
    pub fn retains_arg_async(&self, target: &HirCallTarget, i: usize) -> bool {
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
    pub fn moves_into_container(&self, target: &HirCallTarget, i: usize) -> bool {
        let Some(fid) = self.resolve(target) else {
            return false;
        };
        matches!(
            self.container_move.get(fid as usize).and_then(|p| p.get(i)),
            Some(ContainerMove::Consumes)
        )
    }

    /// `true` when argument `i` of the resolved callee **transfers** — the
    /// caller's binding does not survive the call.
    ///
    /// The disjunction is over two independent stamps and cannot be collapsed
    /// into either: [`Self::keep_of`] answers the body's verdict on a value the
    /// callee parks, and [`Self::moves_into_container`] answers a move-in slot
    /// the reclaim rewrite stamped on the parameter. A `Consumes` slot is a
    /// transfer the body-derived table cannot see — the container holds the
    /// value without the callee ever naming it in a store the scan reads — so
    /// reading `keep_of` alone would narrow consumption and let a use-after-move
    /// through.
    pub fn consumes_arg(&self, target: &HirCallTarget, i: usize) -> bool {
        self.keep_of(target, i) == Keep::Sole || self.moves_into_container(target, i)
    }

    /// `true` when the resolved callee **declared** argument `i` as `own`, for
    /// a value it then holds alone ([`Keep::declared`] — `own` on a `Shared<T>`
    /// asks for one more reference, which a borrowed handle can give).
    ///
    /// A question [`Self::consumes_arg`] cannot answer, because the two come
    /// apart: a body that parks a borrowed parameter in a field takes possession
    /// of it exactly as an `own` parameter does — the caller's binding is dead
    /// either way — but only a parameter that *asked* for ownership can be
    /// refused a borrow. Where the body takes a value the signature said it
    /// borrows, the callee is the one holding the contradiction, and blaming the
    /// caller at the call site reports a fault the caller did not commit.
    pub fn declares_own(&self, target: &HirCallTarget, i: usize) -> bool {
        self.resolve(target).is_some_and(|fid| {
            self.param_declared
                .get(fid as usize)
                .and_then(|p| p.get(i))
                .is_some_and(|keep| *keep == Keep::Sole)
        })
    }

    /// The rung constructor `fid` keeps its value argument `i` at. `i` counts
    /// the value arguments of a `new Class(..)` site, so the implicit receiver
    /// at parameter 0 is skipped ([`ALLOC_SELF_OFFSET`]).
    ///
    /// Read from the **resolved constructor**, never from the class: a class
    /// may declare several, and a class-keyed answer is whichever of them the
    /// table happened to record last. Answering with the wrong one is not
    /// merely imprecise — a site running a constructor that parks its argument
    /// would be told the value is the caller's to free, and both sides would
    /// release it.
    pub fn ctor_keep_of_fid(&self, fid: u32, i: usize) -> Keep {
        let param = i.saturating_add(ALLOC_SELF_OFFSET);
        let stored = self
            .store_away
            .get(fid as usize)
            .and_then(|p| p.get(param))
            .copied()
            .unwrap_or_default();
        let declared = self
            .param_declared
            .get(fid as usize)
            .and_then(|p| p.get(param))
            .copied()
            .unwrap_or(Keep::Nothing);
        stored.join(declared)
    }

    /// Every value argument a `new Class(..)` site hands its constructor, with
    /// what the constructor **that site runs** does with it. Empty for an
    /// expression that is not an allocation.
    ///
    /// The verdicts are materialised, so the result borrows the allocation and
    /// not the tables: a caller holding `&mut` to the program mutates it while
    /// walking the arguments. One entry point for the constructor facts — the
    /// site resolves its constructor once ([`HirExpr::allocation_ctor_fid`]) and
    /// each argument reads the rung of that constructor. A site with no stamped
    /// constructor reads [`Keep::Retained`]: the edge is unresolved, and the
    /// direction that leaks is the only safe one, exactly as [`Self::retains_arg`]
    /// does for a call it cannot name.
    pub fn allocation_ctor_args<'a>(&self, alloc: &'a HirExpr) -> Vec<ConstructorArgument<'a>> {
        let fid = alloc.allocation_ctor_fid();
        alloc
            .allocation_args()
            .unwrap_or_default()
            .iter()
            .enumerate()
            .map(|(position, value)| ConstructorArgument {
                value,
                keep: fid.map_or(Keep::Retained, |fid| self.ctor_keep_of_fid(fid.0, position)),
                declared_own: fid.is_some_and(|fid| {
                    self.param_declared
                        .get(fid.0 as usize)
                        .and_then(|p| p.get(position.saturating_add(ALLOC_SELF_OFFSET)))
                        .is_some_and(|keep| *keep == Keep::Sole)
                }),
            })
            .collect()
    }

    /// `true` when a store of a value of type `ty` into a place that outlives
    /// the binding **moves** it — the binding that held the value is dead once
    /// the store lands, and reading it afterwards is a use-after-move.
    ///
    /// The rung is [`Keep::Sole`] and no other. A co-owning store keeps the
    /// caller's reference, and a copied value type duplicates no resource, so
    /// neither takes the binding — consuming on either is what a boolean
    /// retention fact did, and it rejects every `Shared`-storing store there is.
    ///
    /// The rule itself is [`Keep::of_stored_type`], the same one [`store_away`]
    /// applies to a callee's parameter. Asked of the *value's type* rather than
    /// of the store site, because what a store does to a value is what the type
    /// says it does: a site that re-derived it from its own shape would be a
    /// second opinion on a question already answered.
    pub fn store_consumes(&self, ty: &HirType) -> bool {
        Keep::of_stored_type(ty, self) == Keep::Sole
    }
}

/// The captured half of [`Keep::of_stored_type`] — the definitions of
/// [`HirProgram`], read by `TypeId.0`.
///
/// An id the table does not reach reads as a value type owning something, which
/// lands the rung on `Retained` and never on `Sole`. Only a table built from a
/// program wider than its own type list can be missing an entry; the direction
/// is chosen for the consumer that asks per store site, where a `Sole` invented
/// for an unproven id rejects a valid program.
impl StoredTypes for OwnershipFacts {
    fn names_value_type(&self, id: TypeId) -> bool {
        self.value_types.get(id.0 as usize).copied().unwrap_or(true)
    }

    fn names_inert_value_type(&self, id: TypeId) -> bool {
        self.inert_value_types
            .get(id.0 as usize)
            .copied()
            .unwrap_or(false)
    }
}

#[cfg(test)]
mod tests {
    use axle_hir::{
        ArraySize, FunctionId, HirCallTarget, HirFunctionKind, HirProgram, HirType, HirTypeDef,
        TypeId,
    };

    use super::OwnershipFacts;
    use crate::ownership::param::keep::Keep;
    use crate::test_support::analyze_code;

    /// The call target of the function named `name`, which must exist. Ids are
    /// minted in `program.functions` order, which is the order
    /// [`OwnershipFacts`]'s tables are built in.
    fn target_of(program: &HirProgram, name: &str) -> HirCallTarget {
        let fid = program
            .functions
            .iter()
            .position(|f| f.name == name)
            .unwrap_or_else(|| panic!("the guard program declares no `{name}`"));
        HirCallTarget::Function(FunctionId::new(fid as u32))
    }

    /// The class id of the class named `name`, which must exist.
    fn class_of(program: &HirProgram, name: &str) -> u32 {
        program
            .types
            .iter()
            .find(|(_, def)| matches!(def, HirTypeDef::Class { name: n, .. } if n == name))
            .map(|(id, _)| id.0)
            .unwrap_or_else(|| panic!("the guard program declares no `{name}`"))
    }

    /// `FunctionId.0` of the constructor `class_name` declares — the ctor the
    /// facts are keyed by, which is the function's position in the table.
    fn ctor_fid_of(program: &HirProgram, class_name: &str) -> u32 {
        let class = class_of(program, class_name);
        let at = program
            .functions
            .iter()
            .position(
                |f| matches!(f.kind, HirFunctionKind::Constructor { class: c, .. } if c.0 == class),
            )
            .unwrap_or_else(|| panic!("`{class_name}` declares no constructor"));
        u32::try_from(at).expect("a function table smaller than u32::MAX")
    }

    /// A constructor that parks a *borrowed* value parameter in a field
    /// retains it, whatever the convention says. Reading only the declared
    /// convention answers `false` here, and `false` is the direction that ties
    /// the argument to the container's arena — or promotes it onto the frame —
    /// while the container's teardown still frees it.
    #[test]
    fn test_ctor_retains_arg_reads_the_body_when_the_convention_says_borrowed() {
        let src = "class Holder {
    pub(file) data : i64[];

    constructor(xs : i64[]) {
        self.data = xs;
    }
}
fn main() : void {
    let mut buf : i64[] = malloc<i64>(2);
    let h = new Holder(buf);
}
";
        let hir = analyze_code(src).expect("the guard program must compile");
        let facts = OwnershipFacts::build(&hir);
        assert!(
            facts
                .ctor_keep_of_fid(ctor_fid_of(&hir, "Holder"), 0)
                .retains(),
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
    let mut c = new Counter(3);
}
";
        let hir = analyze_code(src).expect("the guard program must compile");
        let facts = OwnershipFacts::build(&hir);
        assert!(!facts
            .ctor_keep_of_fid(ctor_fid_of(&hir, "Counter"), 0)
            .retains());
    }

    /// The distinction the boolean cannot make, on the two constructors that
    /// differ only in what they park: a buffer parked in a field is **taken**,
    /// a `Shared` parked in a field is only **co-owned**. Both read `true` from
    /// the retention boolean, and a consumer that consumes on that bit rejects
    /// the second — every `Shared`-storing constructor there is.
    #[test]
    fn test_ctor_keep_of_distinguishes_a_taken_buffer_from_a_co_owned_shared() {
        let src = "class Holder {
    pub(file) data : i64[];

    constructor(xs : i64[]) {
        self.data = xs;
    }
}
class Node {
    pub(file) next : Shared<Node>;

    constructor(n : Shared<Node>) {
        self.next = n;
    }
}
";
        let hir = analyze_code(src).expect("the guard program must compile");
        let facts = OwnershipFacts::build(&hir);

        assert_eq!(
            facts.ctor_keep_of_fid(ctor_fid_of(&hir, "Holder"), 0),
            Keep::Sole
        );
        assert_eq!(
            facts.ctor_keep_of_fid(ctor_fid_of(&hir, "Node"), 0),
            Keep::Retained
        );
    }

    /// A constructor the body settles nothing about reads its declared
    /// convention: `own` takes the value, and a parameter the body only reads
    /// takes nothing — which is what keeps an argument promotable.
    #[test]
    fn test_ctor_keep_of_falls_back_to_the_declared_convention() {
        let src = "class Taker {
    n : i64;

    constructor(own start : i64) {
        self.n = start;
    }
}
class Counter {
    n : i64;

    constructor(start : i64) {
        self.n = start + 1;
    }
}
";
        let hir = analyze_code(src).expect("the guard program must compile");
        let facts = OwnershipFacts::build(&hir);

        assert_eq!(
            facts.ctor_keep_of_fid(ctor_fid_of(&hir, "Taker"), 0),
            Keep::Sole
        );
        assert_eq!(
            facts.ctor_keep_of_fid(ctor_fid_of(&hir, "Counter"), 0),
            Keep::Nothing
        );
    }

    /// Two constructors of one class, each settling a different parameter: the
    /// facts answer for the constructor the **site** resolved, so the argument
    /// of the one that parks it is retained while the other's is not. A
    /// class-keyed table records whichever constructor was built last and
    /// answers both questions with it — the direction that frees an argument a
    /// field still holds.
    #[test]
    fn test_ctor_facts_follow_the_constructor_the_site_resolved() {
        let src = "class Holder {
    pub(file) data : i64[];

    constructor(xs : i64[]) {
        self.data = xs;
    }
    constructor(seed : i64) {
        self.data = malloc<i64>(1);
        self.data[0] = seed;
    }
}
fn main() : void {
    let mut buf : i64[] = malloc<i64>(2);
    let a = new Holder(buf);
    let b = new Holder(7);
}
";
        let hir = analyze_code(src).expect("the guard program must compile");
        let facts = OwnershipFacts::build(&hir);
        let holder = class_of(&hir, "Holder");
        let mut fids: Vec<u32> = hir
            .functions
            .iter()
            .enumerate()
            .filter(|(_, f)| {
                matches!(f.kind, HirFunctionKind::Constructor { class: c, .. } if c.0 == holder)
            })
            .map(|(at, _)| u32::try_from(at).expect("a function table smaller than u32::MAX"))
            .collect();
        fids.sort_unstable();
        assert_eq!(fids.len(), 2, "the guard class declares two constructors");
        let (parks, fills) = (fids[0], fids[1]);
        assert_eq!(facts.ctor_keep_of_fid(parks, 0), Keep::Sole);
        assert!(!facts.ctor_keep_of_fid(fills, 0).retains());
    }

    /// The rung of a declared convention on a plain function, read off the
    /// signature only where the body settled nothing.
    #[test]
    fn test_keep_of_reads_a_declared_own_as_sole_and_a_read_as_nothing() {
        let src = "fn take(own xs : i64[]) : void {
    let mut n : i64 = xs.length;
}
fn peek(xs : i64[]) : i64 {
    return xs.length;
}
";
        let hir = analyze_code(src).expect("the guard program must compile");
        let facts = OwnershipFacts::build(&hir);

        assert_eq!(
            facts.keep_of(&target_of(&hir, "take"), 0),
            Keep::Sole,
            "`own` transfers the value"
        );
        assert_eq!(
            facts.keep_of(&target_of(&hir, "peek"), 0),
            Keep::Nothing,
            "a borrow the body only reads keeps nothing"
        );
    }

    /// A target with no `HirParameter` list to read — a constructor reached
    /// through its allocation node — keeps the value alive without taking it.
    /// `Sole` here would consume a binding on a claim nothing supports.
    #[test]
    fn test_keep_of_reads_an_unresolved_target_as_retained() {
        let hir = analyze_code("fn f(a : i64) : void {}\n").expect("compiles");
        let facts = OwnershipFacts::build(&hir);
        assert_eq!(
            facts.keep_of(&HirCallTarget::Constructor(TypeId::new(1)), 0),
            Keep::Retained
        );
    }

    /// An index the table does not reach is the same case: nothing is proven,
    /// so the answer is the retention that keeps the value alive rather than
    /// the transfer that would consume it.
    #[test]
    fn test_keep_of_reads_a_row_the_table_does_not_reach_as_retained() {
        let hir = analyze_code("fn f(a : i64) : void {}\n").expect("compiles");
        let facts = OwnershipFacts::build(&hir);
        let past_the_end = HirCallTarget::Function(FunctionId::new(u32::MAX));
        assert_eq!(facts.keep_of(&past_the_end, 0), Keep::Retained);
    }

    /// The type id of the declaration named `name`, whatever kind it is — the
    /// store question is asked of a `HirType::User`, which spells a class, a
    /// struct and an enum alike.
    fn type_of(program: &HirProgram, name: &str) -> TypeId {
        program
            .types
            .iter()
            .find(|(_, def)| def.name() == name)
            .map(|(id, _)| *id)
            .unwrap_or_else(|| panic!("the guard program declares no `{name}`"))
    }

    /// A program with one of each kind a `User(id)` can name: an inert struct,
    /// a struct owning a resource, and a class.
    fn store_types() -> HirProgram {
        analyze_code(
            "struct Point { pub x : i32; pub y : i32; }
struct Label { pub text : string; pub weight : i32; }
class Box { pub(file) n : i64; constructor(v : i64) { self.n = v; } }
",
        )
        .expect("the guard program must compile")
    }

    /// A buffer and a class are stored as the thing itself, so a store into a
    /// field takes the value and the binding that held it is dead.
    #[test]
    fn test_store_consumes_reads_a_buffer_and_a_class_as_a_move() {
        let hir = store_types();
        let facts = OwnershipFacts::build(&hir);
        let buffer = HirType::Array {
            elem: Box::new(HirType::I64),
            size: ArraySize::Dynamic,
        };
        assert!(
            facts.store_consumes(&buffer),
            "a buffer is taken by the slot"
        );
        assert!(
            facts.store_consumes(&HirType::User(type_of(&hir, "Box"))),
            "a class binding is a pointer, and the slot takes it"
        );
    }

    /// The two shapes a store leaves alone, and the reason the question is not
    /// the retention bit: a `Shared` is co-owned, so the slot's reference is
    /// one more of several, and a value type is **copied**, so the caller's
    /// binding names an object the slot never touched. Consuming on either
    /// rejects a program that is correct — every `Shared`-storing store, and
    /// every call that takes a struct.
    #[test]
    fn test_store_consumes_reads_a_co_owned_value_and_a_value_type_as_no_move() {
        let hir = store_types();
        let facts = OwnershipFacts::build(&hir);
        let shared = HirType::HeapShared(Box::new(HirType::User(type_of(&hir, "Box"))));
        assert!(!facts.store_consumes(&shared), "a co-owned store incs");
        assert!(
            !facts.store_consumes(&HirType::User(type_of(&hir, "Point"))),
            "a copy that owns nothing leaves the source untouched"
        );
        assert!(
            !facts.store_consumes(&HirType::User(type_of(&hir, "Label"))),
            "a copy that owns a resource is still a copy"
        );
    }

    /// `own` on a `Shared<T>` hands the callee one more reference and leaves
    /// the caller's handle live; `own` on anything else transfers it.
    #[test]
    fn test_keep_of_own_shared_param_is_retained_not_sole() {
        use axle_common::OwnershipKind;
        let shared = HirType::HeapShared(Box::new(HirType::User(TypeId::new(7))));
        let facts = OwnershipFacts::from_typed_tables(
            vec![vec![
                (OwnershipKind::Owned, shared),
                (OwnershipKind::Owned, HirType::I64),
            ]],
            Vec::new(),
        );
        let target = HirCallTarget::Function(FunctionId::new(0));
        assert_eq!(facts.keep_of(&target, 0), Keep::Retained);
        assert_eq!(facts.keep_of(&target, 1), Keep::Sole);
    }

    /// An id the captured table does not reach is not proven to name a class,
    /// so the store does not consume on it. The direction is the one that
    /// leaves a diagnostic unraised rather than the one that rejects a valid
    /// program.
    #[test]
    fn test_store_consumes_reads_an_id_the_table_does_not_reach_as_no_move() {
        let facts = OwnershipFacts::from_tables(Vec::new(), Vec::new());
        assert!(!facts.store_consumes(&HirType::User(TypeId::new(7))));
    }
}

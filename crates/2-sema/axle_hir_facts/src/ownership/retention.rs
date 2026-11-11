//! `OwnershipFacts` — the single *definition* of "how does this callee treat
//! its argument", built from the program by each pass that reads it.
//!
//! Every reader needs the same two facts: a call target → `FunctionId`
//! resolution and a per-parameter `own` lookup. Readers are the escape / arena
//! promoter (`hir_passes::escape`, shared with `drop_insertion`) and the FFI-string
//! owner; a divergence between them mis-frees or leaks silently.
//!
//! One definition, one build per reader: the readers sit at different stages and
//! the rewrites between them (`upsert_idiom`, `materialize_temps`,
//! `drop_insertion`, `async_lowering`) leave an earlier table describing call sites
//! that no longer exist.
//!
//! It carries the raw tables (`param_ownership`, `param_declared`, `method_fids`,
//! `is_async`, `container_move`) plus the predicate *variants* each consumer needs,
//! which genuinely differ (escape also reads the `container_move` move-in edge; the
//! FFI-string owner adds an "any method may retain" rule), so the shared part is
//! tables and resolution, not one verdict.
//!
//! The move check (`hir_checks::ownership::flow`) reads [`Self::consumes_arg`] and
//! [`Self::allocation_ctor_args`], so declaration and body are consulted once.
//!
//! The constructor facts take the **allocation site**, not the class: only the
//! constructor the site resolved to ([`HirExpr::allocation_ctor_fid`]) says what
//! happens to its arguments.

use std::collections::HashSet;

use axle_common::OwnershipKind;
use axle_hir::builtins::builtin_retains_arg;
use axle_hir::{
    BodyKeep, ContainerMove, FunctionId, HirCallTarget, HirExpr, HirFunction, HirProgram, HirType,
    HirTypeDef, TypeId,
};

use crate::call::resolve::ALLOC_SELF_OFFSET;
use crate::ownership::param::keep::{Keep, StoredTypes};
use crate::ownership::param::store_away;

#[cfg(any(test, feature = "testing"))]
mod testing;

/// Argument position of the receiver in every method-shaped call: sema
/// prepends `self`, so a callee's first parameter is the receiver.
const RECEIVER_ARGUMENT: usize = 0;

/// Per-callee argument-ownership facts, indexed by id so an inner loop answers in
/// O(1) without re-borrowing the program.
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
    /// `container_move` disposition by `FunctionId.0` → param index. A `Consumes`
    /// param moves its argument into an owned container slot, so it outlives the
    /// call and a `HeapAlloc` passed there stays heap-resident. Stamped by the
    /// reclaim rewrite (`hir_builder::stdlib_class::instantiate::element_ownership`).
    container_move: Vec<Vec<ContainerMove>>,
    /// `FunctionId.0` → param index → the rung the callee keeps the parameter at
    /// once it outlives the call (a field, element, slot behind a pointer). Derived
    /// from the body by [`super::param::store_away`], since a `borrowed` parameter
    /// stored into a field is retained while declaring it is not.
    store_away: Vec<Vec<Keep>>,
    /// `TypeId.0` → the id names a value type (a struct or enum, copied into its
    /// slot). The definition half of [`Keep::of_stored_type`], captured at build
    /// time because a later pass asks about a *store site* with the program out of
    /// reach.
    value_types: Vec<bool>,
    /// …of those, the ones owning nothing, transitively.
    inert_value_types: Vec<bool>,
    /// `FunctionId.0` of every shared `(trait, method)` dispatcher. Each forwards
    /// its receiver to a trait method, whose receiver is a borrow E0513 forbids
    /// storing, so no implementer keeps it. Without this the syntactic
    /// `store_away` reads that forwarding call as a capture and every caller
    /// withholds the release of the local it passes as a receiver.
    borrow_receiver_fns: HashSet<u32>,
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
        let borrow_receiver_fns = program
            .trait_call_dispatchers
            .values()
            .map(|f| f.0)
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
            borrow_receiver_fns,
        }
    }

    /// A call target's `FunctionId.0`, or `None` for a target with no static
    /// parameter list (constructor, builtin, trait method, vector builtin, lambda,
    /// import), which gets the conservative "retains" default.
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

    /// Whether the resolved callee keeps argument `i` past return: its parameter is
    /// `own` ([`OwnershipKind::retains_argument`]) **or** its body parks it (the
    /// `store_away` table, read first, since the convention answers `false` there,
    /// the double-free direction). An unresolved callee or out-of-range index is
    /// `true`. Read by escape and `drop_insertion`; the FFI-string owner layers its
    /// own policy on top.
    pub fn retains_arg(&self, target: &HirCallTarget, i: usize) -> bool {
        // A builtin's row declares whether it keeps an argument.
        if let HirCallTarget::Builtin(id) = target {
            return builtin_retains_arg(*id);
        }
        // A trait method's argument 0 is the receiver `self`, a borrow: E0513
        // refuses storing a borrow into a field or element, so no implementer
        // can keep it past the call. Its concrete body is a run-time choice,
        // which is why it cannot be resolved like a `Method`; the receiver's
        // convention is nevertheless the one every method has.
        if matches!(target, HirCallTarget::TraitMethod { .. }) && i == RECEIVER_ARGUMENT {
            return false;
        }
        let Some(fid) = self.resolve(target) else {
            return true;
        };
        // A shared trait dispatcher lends its receiver to a method that cannot
        // store it; the syntactic `store_away` cannot see that.
        if i == RECEIVER_ARGUMENT && self.borrow_receiver_fns.contains(&fid) {
            return false;
        }
        // A parked parameter outlives the call whatever its convention says; read
        // first, since the convention would answer `false` (a double free).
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

    /// The rung the resolved callee keeps argument `i` at, the refinement
    /// [`Self::retains_arg`] collapses to a bit: [`Keep::Nothing`] leaves the
    /// caller's binding alone, [`Keep::Retained`] keeps a hold without taking
    /// possession, [`Keep::Sole`] takes the value. Only the last kills the binding,
    /// the question a boolean cannot ask.
    ///
    /// Signature and body are **joined**: the body can raise the rung above the
    /// declaration (a `borrowed` parameter parked in a field takes the value) but
    /// never lower it, since an `own` parameter transfers whatever the body then
    /// does; reading the body alone would let a store of a copied scalar erase a
    /// declared `own`. The two agree by construction
    /// (`keep_of(t, i).retains() == retains_arg(t, i)`), so the rung moves no
    /// existing verdict.
    pub fn keep_of(&self, target: &HirCallTarget, i: usize) -> Keep {
        if let HirCallTarget::Builtin(id) = target {
            return Keep::of_builtin(*id);
        }
        // The receiver of a trait method is a borrow — see
        // [`Self::retains_arg`]; the rung stays `Nothing` here so the two
        // answers agree.
        if matches!(target, HirCallTarget::TraitMethod { .. }) && i == RECEIVER_ARGUMENT {
            return Keep::Nothing;
        }
        let Some(fid) = self.resolve(target) else {
            return Keep::Retained;
        };
        // See [`Self::retains_arg`]: the dispatcher's receiver is a borrow.
        if i == RECEIVER_ARGUMENT && self.borrow_receiver_fns.contains(&fid) {
            return Keep::Nothing;
        }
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
            // Nothing is proven. `Retained`, not `Sole`: it keeps the value alive as
            // [`Self::retains_arg`] owes, while consuming on an unsupported claim
            // rejects valid programs.
            .unwrap_or(Keep::Retained);
        stored.join(declared)
    }

    /// The row an export carries for `function`: the rung each parameter is
    /// kept at, declaration and body joined ([`Self::keep_of`]).
    ///
    /// Joined, because the consumer rebuilds the declaration with every
    /// parameter borrowed: an `own` the export did not restate would be lost
    /// with the body.
    pub fn exported_keeps(&self, function: &HirFunction) -> Vec<BodyKeep> {
        let target = HirCallTarget::Function(function.id);
        (0..function.params.len())
            .map(|index| self.keep_of(&target, index).exported())
            .collect()
    }

    /// What `function`'s **body** does with its parameter at `index`, the
    /// declaration left out.
    ///
    /// The callee's side of [`Self::keep_of`]: a caller acts on the joined rung,
    /// and a body that takes over a `borrowed` parameter its callers surrender
    /// must read the very rung that made them surrender it.
    pub fn body_keep_of_param(&self, function: FunctionId, index: usize) -> Keep {
        self.store_away
            .get(function.0 as usize)
            .and_then(|params| params.get(index))
            .copied()
            .unwrap_or_default()
    }

    /// The escape-pass variant of [`Self::retains_arg`]: an `async` callee retains
    /// EVERY argument (moved into a heap coroutine frame the caller's `Future`
    /// owns). It can only widen the heap-resident set.
    pub fn retains_arg_async(&self, target: &HirCallTarget, i: usize) -> bool {
        if let Some(fid) = self.resolve(target) {
            if self.is_async.get(fid as usize).copied().unwrap_or(true) {
                return true;
            }
        }
        self.retains_arg(target, i)
    }

    /// Whether argument `i` of the resolved callee is **moved into an owned
    /// container slot** (`container_move == Consumes`): it lives on in the
    /// container, so a `HeapAlloc` passed there stays heap-resident; escape reads
    /// it like [`Self::retains_arg_async`]. An unresolved callee is `false`, its
    /// escape already covered by `retains_arg`'s unknown default.
    pub fn moves_into_container(&self, target: &HirCallTarget, i: usize) -> bool {
        let Some(fid) = self.resolve(target) else {
            return false;
        };
        matches!(
            self.container_move.get(fid as usize).and_then(|p| p.get(i)),
            Some(ContainerMove::Consumes)
        )
    }

    /// Whether argument `i` of the resolved callee **transfers**: the caller's
    /// binding does not survive the call.
    ///
    /// A disjunction of two independent stamps: [`Self::keep_of`] (the body's
    /// verdict on a parked value) and [`Self::moves_into_container`] (a move-in slot
    /// the reclaim rewrite stamped). A `Consumes` slot is a transfer the body scan
    /// cannot see, so `keep_of` alone would let a use-after-move through.
    pub fn consumes_arg(&self, target: &HirCallTarget, i: usize) -> bool {
        self.keep_of(target, i) == Keep::Sole || self.moves_into_container(target, i)
    }

    /// Whether the resolved callee **declared** argument `i` as `own` for a value
    /// it then holds alone ([`Keep::declared`]; `own` on a `Shared<T>` asks for one
    /// more reference, which a borrowed handle can give).
    ///
    /// [`Self::consumes_arg`] cannot answer this: a body parking a borrowed
    /// parameter takes possession as an `own` one does, but only a parameter that
    /// *asked* for ownership can be refused a borrow. Where the body contradicts
    /// the signature the fault is the callee's, not the caller's.
    pub fn declares_own(&self, target: &HirCallTarget, i: usize) -> bool {
        self.resolve(target).is_some_and(|fid| {
            self.param_declared
                .get(fid as usize)
                .and_then(|p| p.get(i))
                .is_some_and(|keep| *keep == Keep::Sole)
        })
    }

    /// The rung constructor `fid` keeps its value argument `i` at; `i` counts a
    /// `new Class(..)` site's value arguments, skipping the receiver
    /// ([`ALLOC_SELF_OFFSET`]).
    ///
    /// Read from the **resolved constructor**, never the class: a class-keyed answer
    /// is whichever overload was recorded last, and a site running a constructor
    /// that parks its argument would be told it is the caller's to free.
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

    /// Every value argument a `new Class(..)` site hands its constructor, with what
    /// the constructor **that site runs** does with it; empty for a non-allocation.
    ///
    /// Materialised, so the result borrows the allocation, not the tables, and a
    /// caller holding `&mut` to the program can mutate while walking. A site with no
    /// stamped constructor reads [`Keep::Retained`]: unresolved, and the leaking
    /// direction is the safe one, as in [`Self::retains_arg`].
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

    /// Whether storing a value of type `ty` into a place that outlives the binding
    /// **moves** it, killing the binding. Only [`Keep::Sole`] does: a co-owning
    /// store keeps the caller's reference and a copied value type duplicates no
    /// resource, and consuming on either would reject every `Shared`-storing store.
    ///
    /// The rule is [`Keep::of_stored_type`], as [`store_away`] applies to a
    /// callee's parameter, asked of the *value's type* since a site re-deriving it
    /// from its own shape would be a second opinion.
    pub fn store_consumes(&self, ty: &HirType) -> bool {
        Keep::of_stored_type(ty, self) == Keep::Sole
    }
}

/// The captured half of [`Keep::of_stored_type`]: the type definitions, by
/// `TypeId.0`. An id the table does not reach reads as a value type owning
/// something, landing on `Retained`, never `Sole`: a `Sole` invented for an unproven
/// id would reject a valid program.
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
    fn test_ctor_keep_reads_the_body_when_the_convention_says_borrowed() {
        let src = "class Holder {
    pub(file) data : i64[];

    constructor(xs : i64[]) {
        self.data = xs;
    }
}
fn main() : void {
    let mut buf : i64[] = new i64[2];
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
    fn test_ctor_keep_is_nothing_for_a_parameter_the_body_only_reads() {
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
        self.data = new i64[1];
        self.data[0] = seed;
    }
}
fn main() : void {
    let mut buf : i64[] = new i64[2];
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

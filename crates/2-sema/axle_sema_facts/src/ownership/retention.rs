//! [`OwnershipFacts`] — the single *definition* of "how does this callee treat
//! its argument", built from the program by each pass that reads it.
//!
//! Every reader needs the same two facts: a call target → [`FunctionId`]
//! resolution and a per-parameter `own` lookup. Readers are the escape / arena
//! promoter (`hir_passes::escape`, shared with `drop_insertion`) and the
//! FFI-string owner; a divergence between them mis-frees or leaks silently.
//!
//! One definition, one build per reader: the readers sit at different stages, and
//! each rewrite between them (`upsert_idiom`, `materialize_temps`,
//! `drop_insertion`, `machine_lowering`) can remove the call sites an earlier table
//! describes.
//!
//! It carries the raw tables (`param_ownership`, `param_declared`, `method_fids`,
//! `machine_forms`, `container_move`) plus the predicate *variants* each consumer needs,
//! which genuinely differ (escape also reads the `container_move` move-in edge; the
//! owned-string pass refuses every trait slot), so the shared part is
//! tables and resolution, not one verdict.
//!
//! The move check (`hir_checks::ownership::flow`) reads
//! [`OwnershipFacts::consumes_arg`] and
//! [`OwnershipFacts::allocation_ctor_args`], so declaration and body are
//! consulted once.
//!
//! The constructor facts take the **allocation site**, not the class: only the
//! constructor the site resolved to ([`HirExpr::allocation_ctor_fid`]) says what
//! happens to its arguments.

use axle_common::OwnershipKind;
use axle_hir_core::ids::{FunctionId, LocalId};
use axle_hir_core::ty::HirType;
use axle_hir_core::verdict::{BodyKeep, ContainerMove, MachineForm, ResultAlias, Retention};

use axle_hir::expr::{HirCallTarget, HirExpr};
use axle_hir::program::{HirFunction, HirProgram};

use crate::call::resolve::ALLOC_SELF_OFFSET;
use crate::call::trait_rows::TraitRows;
use crate::ownership::param::keep::Keep;
use crate::ownership::param::store_away;

mod aliases;
mod given;
mod kept;
pub mod lent_results;
mod released;
mod stored_types;
#[cfg(any(test, feature = "testing"))]
mod testing;

pub use kept::ArgumentHolders;
use kept::ImplementerSet;

/// Per-callee argument-ownership facts, indexed by id so an inner loop answers in
/// O(1) without re-borrowing the program.
pub struct OwnershipFacts {
    /// Parameter ownership by `FunctionId` → param index.
    param_ownership: Vec<Vec<OwnershipKind>>,
    /// The rung each parameter's declaration keeps its argument at, by
    /// `FunctionId` → param index ([`Keep::declared`]).
    param_declared: Vec<Vec<Keep>>,
    /// Method dispatch: class → method → function, the slots
    /// [`axle_hir::program::HirTypeDef::method_slots`] names, so a struct or enum method resolves
    /// here exactly as `HirProgram::resolve_call_fid` resolves it.
    method_fids: Vec<Vec<FunctionId>>,
    /// `machine` by `FunctionId` — a machine callee heap-frames every
    /// argument regardless of the declared convention.
    machine_forms: Vec<MachineForm>,
    /// `container_move` disposition by `FunctionId` → param index. A `Consumes`
    /// param moves its argument into an owned container slot, so it outlives the
    /// call and a `HeapAlloc` passed there stays heap-resident. Stamped by the
    /// reclaim rewrite (`hir_builder::stdlib_class::instantiate::element_ownership`).
    container_move: Vec<Vec<ContainerMove>>,
    /// `FunctionId` → param index → the rung the callee keeps the parameter at
    /// once it outlives the call (a field, element, slot behind a pointer). Derived
    /// from the body by [`super::param::store_away`], since a `borrowed` parameter
    /// stored into a field is retained while declaring it is not.
    store_away: Vec<Vec<Keep>>,
    /// `TypeId` → the id names a value type (a struct or enum, copied into its
    /// slot). The definition half of [`Keep::of_stored_type`], captured at build
    /// time because a later pass asks about a *store site* with the program out of
    /// reach.
    value_types: Vec<bool>,
    /// …of those, the ones owning nothing, transitively.
    inert_value_types: Vec<bool>,
    /// …and the ones that name no storage either
    /// ([`OwnershipFacts::names_no_storage`]).
    plain_value_types: Vec<bool>,
    /// The bodies a trait slot can run. A call through one keeps an argument
    /// at the join of what each declarer does with it: the body is a
    /// run-time choice, the set it is chosen from is not.
    trait_rows: TraitRows,
    /// Whether `trait_rows` is every declarer the value will ever meet
    /// ([`OwnershipFacts::lends_arg`]).
    declarers: ImplementerSet,
    /// What each function does with its receiver, indexed by `FunctionId`:
    /// the stamp `hir_passes::memory::retention` wrote
    /// ([`HirFunction::receiver_retention`]),
    /// read here rather than solved again.
    receivers: Vec<Retention>,
    /// Which argument each function's result names, indexed by `FunctionId`:
    /// the stamp `hir_passes::memory::result_alias` wrote
    /// ([`HirFunction::result_alias`]).
    results: Vec<ResultAlias>,
}

/// One value argument of a `new Class(..)` site, with what the constructor
/// that site runs does with it ([`OwnershipFacts::allocation_ctor_args`]).
#[derive(Debug, Clone, Copy)]
pub struct ConstructorArgument<'a> {
    /// The argument expression.
    pub value: &'a HirExpr,
    /// The rung the resolved constructor keeps the argument at.
    keep: Keep,
    /// What its body alone does with it, or `None` when no body was read.
    body_keep: Option<Keep>,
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

    /// The object built may use the value after the constructor returns. A function value
    /// counts whatever the constructor keeps: the object may store it and call it later.
    pub fn may_be_used_later(self) -> bool {
        self.retains() || matches!(self.value.ty, HirType::Function(_))
    }

    /// The constructor takes the value: the caller's binding is dead once the
    /// call returns.
    pub fn consumes(self) -> bool {
        self.keep == Keep::Sole
    }

    /// The argument is exactly the bare name `local` and the constructor takes
    /// it: the binding is dead once the constructor returns, so a store of the
    /// new object back under `local` leaves one holder.
    pub fn consumes_local(self, local: LocalId) -> bool {
        self.value.reads_local() == Some(local) && self.consumes()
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
            .map(|(_, def)| def.method_slots().to_vec())
            .collect();
        let trait_rows = TraitRows::of(program);
        let store_away = store_away::build(program, &trait_rows);
        let machine_forms = program.functions.iter().map(|f| f.machine).collect();
        let receivers = program
            .functions
            .iter()
            .map(|f| f.receiver_retention)
            .collect();
        let results = program.functions.iter().map(|f| f.result_alias).collect();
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
        let plain_value_types = program
            .types
            .iter()
            .map(|(id, _)| program.names_no_storage(&HirType::User(*id)))
            .collect();
        Self {
            param_ownership,
            param_declared,
            method_fids,
            machine_forms,
            container_move,
            store_away,
            value_types,
            inert_value_types,
            plain_value_types,
            trait_rows,
            declarers: ImplementerSet::of(program),
            receivers,
            results,
        }
    }

    /// Whether the constructor a `new Class(..)` site runs may leave a copy of the
    /// object it builds somewhere that outlives the frame — the object's address
    /// then escapes through the constructor, not through any use of the result.
    ///
    /// A site that names no constructor runs none (`site_constructor` settles
    /// every class whose chain declares one), so nothing can park the receiver.
    /// A constructor whose body this compilation cannot read
    /// ([`Retention::Unread`]) is a stdlib one compiled into `stdlib.bc`, and the
    /// stdlib build refuses any such constructor its own solve did not find
    /// contained (`build_modules/constructor_retention.rs`), so it parks
    /// nothing. Read as parking, every stdlib object would be handed to a
    /// holder that does not exist and never be released. The one verdict the
    /// allocation lowering frees a raising constructor's block on, so a block
    /// one reader keeps off the stack is a block the other does not free.
    pub fn allocation_may_park_receiver(&self, alloc: &HirExpr) -> bool {
        alloc.allocation_ctor_fid().is_some_and(|fid| {
            matches!(
                self.receivers.get(fid.index()),
                Some(Retention::Kept { .. })
            )
        })
    }

    /// The function a call target names, or `None` for a target with no static
    /// parameter list (constructor, builtin, trait method, vector builtin,
    /// lambda, import). A trait method is answered over its declarers
    /// (`Self::slot_bodies`); the rest get the conservative "retains" default.
    pub fn resolve(&self, target: &HirCallTarget) -> Option<FunctionId> {
        target.named_function(|class, method| {
            self.method_fids
                .get(class.index())
                .and_then(|slots| slots.get(method.index()))
                .copied()
        })
    }

    /// The bodies a trait-method target can run, or `None` for any other target
    /// and for a slot whose declarer set is not known whole.
    fn slot_bodies(&self, target: &HirCallTarget) -> Option<Vec<FunctionId>> {
        let HirCallTarget::TraitMethod {
            trait_id,
            method_index,
        } = target
        else {
            return None;
        };
        self.trait_rows.bodies(*trait_id, *method_index)
    }

    /// Every body a trait call may run, one of which it does. `None` for any other target,
    /// and for a slot a later program can add a body to.
    pub fn bodies_of_a_trait_call(&self, target: &HirCallTarget) -> Option<Vec<FunctionId>> {
        match self.is_open_trait_slot(target) {
            true => None,
            false => self.slot_bodies(target),
        }
    }

    /// Every body a call to `target` may run, none when that is not known.
    fn bodies_run_by(&self, target: &HirCallTarget) -> Vec<FunctionId> {
        self.bodies_of_a_trait_call(target)
            .unwrap_or_else(|| self.resolve(target).into_iter().collect())
    }

    /// The rung the resolved callee keeps argument `i` at, the refinement
    /// [`Self::retains_arg`] collapses to a bit: [`Keep::Nothing`] leaves the
    /// caller's binding alone, [`Keep::Retained`] keeps a hold without taking
    /// possession, [`Keep::Sole`] takes the value. Only the last kills the binding,
    /// the question a boolean cannot ask.
    ///
    /// Signature and body are **joined**: the body can raise the rung above the
    /// declaration (a `borrowed` parameter parked in a field takes the value)
    /// but never lower it, since an `own` parameter transfers whatever the body
    /// then does; reading the body alone would let a store of a copied scalar
    /// erase a declared `own`.
    ///
    /// The two agree by construction (`keep_of(t, i).retains() ==
    /// retains_arg(t, i)`), so the rung moves no existing verdict.
    pub fn keep_of(&self, target: &HirCallTarget, i: usize) -> Keep {
        if let HirCallTarget::Builtin(id) = target {
            return Keep::of_builtin(*id);
        }
        // The join over the slot's bodies, as [`Self::retains_arg`] reads it.
        if let Some(bodies) = self.slot_bodies(target) {
            return bodies
                .into_iter()
                .map(|body| self.keep_of(&HirCallTarget::Function(body), i))
                .fold(Keep::Nothing, Keep::join);
        }
        let Some(fid) = self.resolve(target) else {
            return Keep::Retained;
        };
        self.param_keep(fid, i)
    }

    /// The rung `function` keeps its parameter `index` at, body and declaration joined.
    ///
    /// A parameter no table declares reads `Retained`: nothing is proven of it. That
    /// keeps the value alive, where `Nothing` would have the caller release what the
    /// callee may hold, and `Sole` would refuse valid programs.
    fn param_keep(&self, function: FunctionId, index: usize) -> Keep {
        let declared = self
            .param_declared
            .get(function.index())
            .and_then(|params| params.get(index))
            .copied()
            .unwrap_or(Keep::Retained);
        self.body_keep_of_param(function, index).join(declared)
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
        self.body_keep(function, index).unwrap_or_default()
    }

    /// [`Self::body_keep_of_param`], with `None` for a parameter the table does
    /// not reach: a body nobody read is not one that keeps nothing.
    fn body_keep(&self, function: FunctionId, index: usize) -> Option<Keep> {
        self.store_away
            .get(function.index())
            .and_then(|params| params.get(index))
            .copied()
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

    /// Whether the resolved callee **declared** argument `i` as `own` for a
    /// value it then holds alone (`Keep::declared`; `own` on a `Shared<T>` asks
    /// for one more reference, which a borrowed handle can give).
    ///
    /// [`Self::consumes_arg`] cannot answer this: a body parking a borrowed
    /// parameter takes possession as an `own` one does, but only a parameter that
    /// *asked* for ownership can be refused a borrow. Where the body contradicts
    /// the signature the fault is the callee's, not the caller's.
    pub fn declares_own(&self, target: &HirCallTarget, i: usize) -> bool {
        self.resolve(target).is_some_and(|fid| {
            self.param_declared
                .get(fid.index())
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
    pub fn ctor_keep_of_fid(&self, fid: FunctionId, i: usize) -> Keep {
        self.param_keep(fid, i.saturating_add(ALLOC_SELF_OFFSET))
    }

    /// Every value argument a `new Class(..)` site hands its constructor, with what
    /// the constructor **that site runs** does with it; empty for a non-allocation.
    pub fn allocation_ctor_args<'a>(&self, alloc: &'a HirExpr) -> Vec<ConstructorArgument<'a>> {
        let args = alloc.allocation_args().unwrap_or_default();
        self.constructor_args(alloc.allocation_ctor_fid(), args)
    }

    /// `args`, handed to the constructor `fid` by a `new Class(..)` or a `super(..)`,
    /// with what it does with each.
    ///
    /// Materialised, so the result borrows the arguments, not the tables, and
    /// a caller holding `&mut` to the program can mutate while walking.
    ///
    /// A site with no stamped constructor reads [`Keep::Retained`]: unresolved,
    /// and the leaking direction is the safe one, as in [`Self::retains_arg`].
    pub fn constructor_args<'a>(
        &self,
        fid: Option<FunctionId>,
        args: &'a [HirExpr],
    ) -> Vec<ConstructorArgument<'a>> {
        args.iter()
            .enumerate()
            .map(|(position, value)| ConstructorArgument {
                value,
                keep: fid.map_or(Keep::Retained, |fid| self.ctor_keep_of_fid(fid, position)),
                body_keep: fid.and_then(|fid| {
                    self.body_keep(fid, position.saturating_add(ALLOC_SELF_OFFSET))
                }),
                declared_own: fid.is_some_and(|fid| {
                    self.param_declared
                        .get(fid.index())
                        .and_then(|p| p.get(position.saturating_add(ALLOC_SELF_OFFSET)))
                        .is_some_and(|keep| *keep == Keep::Sole)
                }),
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use axle_hir_core::ids::{FunctionId, TypeId};
    use axle_hir_core::ty::{ArraySize, HirType, TupleShape};
    use axle_hir_core::verdict::HirFunctionKind;

    use axle_hir::expr::HirCallTarget;
    use axle_hir::program::{HirProgram, HirTypeDef};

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
    fn class_of(program: &HirProgram, name: &str) -> TypeId {
        program
            .types
            .iter()
            .find(|(_, def)| matches!(def, HirTypeDef::Class { name: n, .. } if n == name))
            .map(|(id, _)| *id)
            .unwrap_or_else(|| panic!("the guard program declares no `{name}`"))
    }

    /// `FunctionId` of the constructor `class_name` declares — the ctor the
    /// facts are keyed by, which is the function's position in the table.
    fn ctor_fid_of(program: &HirProgram, class_name: &str) -> FunctionId {
        let class = class_of(program, class_name);
        let at = program
            .functions
            .iter()
            .position(
                |f| matches!(f.kind, HirFunctionKind::Constructor { class: c, .. } if c == class),
            )
            .unwrap_or_else(|| panic!("`{class_name}` declares no constructor"));
        FunctionId::new(u32::try_from(at).expect("a function table smaller than u32::MAX"))
    }

    /// The facts and the program answer one question, whichever a reader holds: every
    /// type a value laid out in place can have, and one that names a buffer.
    #[test]
    fn test_names_no_storage_answers_as_the_program_does() {
        let program = analyze_code(
            "enum Tag { A, B }
struct Size { pub w : i32; pub tag : Tag; }
struct Text { pub s : string; }
class Node { pub v : i32; Node(v : i32) { self.v = v; } }
fn main() : i32 { return 0; }",
        )
        .expect("the fixture compiles");
        let facts = OwnershipFacts::build(&program);
        let declared = program.types.iter().map(|(id, _)| HirType::User(*id));
        let bare: Vec<HirType> = declared
            .chain([HirType::I32, HirType::String, HirType::Ptr(None)])
            .collect();

        let fixed = |elem: &HirType| HirType::Array {
            elem: Box::new(elem.clone()),
            size: ArraySize::Static(2),
        };
        let pair = |elem: &HirType| {
            HirType::Tuple(TupleShape::unlabelled(vec![HirType::I32, elem.clone()]))
        };
        let nullable = |elem: &HirType| HirType::Nullable(Box::new(elem.clone()));
        for ty in &bare {
            let held_types = [
                ty.clone(),
                fixed(ty),
                pair(ty),
                nullable(ty),
                fixed(&pair(ty)),
            ];
            for held in held_types {
                assert_eq!(
                    facts.names_no_storage(&held),
                    program.names_no_storage(&held),
                    "{held:?}"
                );
            }
        }
        assert!(facts.names_no_storage(&pair(&HirType::I32)));
        assert!(facts.names_no_storage(&fixed(&HirType::I32)));
    }

    /// The fixture `lends_arg` is asked of: a callee that only reads its
    /// argument, one that keeps it (`own`), one that parks it in a field, and
    /// one whose value is a view of the argument.
    const LENDING: &str = "class Box { pub v : i32; Box(v : i32) { self.v = v; } }
class Holder { pub b : Box; Holder(own b : Box) { self.b = b; } }
fn read(b : Box) : i32 { return b.v; }
fn touch(b : Box) : void { let k : i32 = b.v; }
fn take(own b : Box) : i32 { return b.v; }
fn same(b : Box) : Box { return new Box(b.v); }
fn main() : i32 { return 0; }
";

    /// A struct with one reading method and one that keeps its argument: a
    /// value type whose methods a call names as a `(type, slot)` pair, as it
    /// names a class's.
    const VALUE_TYPE_METHODS: &str = "class Box { pub v : i32; Box(v : i32) { self.v = v; } }
struct Spot {
    pub n : i32 = 0;
    pub fn read(self, b : Box) : i32 { return b.v + self.n; }
    pub fn take(self, own b : Box) : i32 { return b.v; }
}
fn main() : i32 { return 0; }
";

    /// The `(type, slot)` target of the method `method` of the type `type_name`.
    fn method_target(program: &HirProgram, type_name: &str, method: &str) -> HirCallTarget {
        let (class, def) = program
            .types
            .iter()
            .find(|(_, def)| def.name() == type_name)
            .unwrap_or_else(|| panic!("the guard program declares no `{type_name}`"));
        let slot = def
            .method_slots()
            .iter()
            .position(|fid| program.functions[fid.index()].name.ends_with(method))
            .unwrap_or_else(|| panic!("`{type_name}` declares no `{method}`"));
        HirCallTarget::Method {
            class: *class,
            method: axle_hir_core::ids::MethodId::at(slot),
        }
    }

    /// A struct method resolves to its body, as the program's own resolver
    /// resolves it: left unresolved, every argument of every value-type
    /// method call read as kept.
    #[test]
    fn test_resolve_a_value_type_method_names_its_body() {
        let program = analyze_code(VALUE_TYPE_METHODS).expect("the fixture compiles");
        let facts = OwnershipFacts::build(&program);
        for (type_name, method) in [("Spot", "read"), ("Spot", "take")] {
            let target = method_target(&program, type_name, method);
            assert_eq!(
                facts.resolve(&target),
                program.resolve_call_fid(&target),
                "`{type_name}.{method}`"
            );
            assert!(facts.resolve(&target).is_some(), "`{type_name}.{method}`");
        }
    }

    /// Resolved, a struct method answers for its parameters: a borrowed one is
    /// lent, an `own` one is kept.
    #[test]
    fn test_retains_arg_a_struct_method_answers_for_its_parameters() {
        let program = analyze_code(VALUE_TYPE_METHODS).expect("the fixture compiles");
        let facts = OwnershipFacts::build(&program);
        assert!(!facts.retains_arg(&method_target(&program, "Spot", "read"), 1));
        assert!(facts.retains_arg(&method_target(&program, "Spot", "take"), 1));
    }

    #[test]
    fn test_lends_arg_a_reading_callee_with_a_scalar_value_lends() {
        let program = analyze_code(LENDING).expect("the lending fixture compiles");
        let facts = OwnershipFacts::build(&program);
        assert!(facts.lends_arg(&target_of(&program, "read"), 0, &HirType::I32));
        assert!(facts.lends_arg(&target_of(&program, "touch"), 0, &HirType::Unit));
    }

    #[test]
    fn test_lends_arg_an_own_parameter_does_not_lend() {
        let program = analyze_code(LENDING).expect("the lending fixture compiles");
        let facts = OwnershipFacts::build(&program);
        assert!(!facts.lends_arg(&target_of(&program, "take"), 0, &HirType::I32));
    }

    /// A value that may hold storage may name the argument, so nothing is
    /// proven lent whatever the callee does with it.
    #[test]
    fn test_lends_arg_a_value_holding_storage_is_not_proven_lent() {
        let program = analyze_code(LENDING).expect("the lending fixture compiles");
        let facts = OwnershipFacts::build(&program);
        let object = HirType::HeapOwned(Box::new(HirType::User(class_of(&program, "Box"))));
        assert!(!facts.lends_arg(&target_of(&program, "same"), 0, &object));
    }

    /// An unresolved callee keeps what it is given.
    #[test]
    fn test_lends_arg_an_unresolved_callee_does_not_lend() {
        let program = analyze_code(LENDING).expect("the lending fixture compiles");
        let facts = OwnershipFacts::build(&program);
        let unknown = HirCallTarget::Function(FunctionId::new(u32::MAX));
        assert!(!facts.lends_arg(&unknown, 0, &HirType::I32));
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

    Holder(xs : i64[]) {
        self.data = xs;
    }
}
fn main() : void {
    var buf : i64[] = new i64[2];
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

    Counter(start : i64) {
        self.n = start + 1;
    }
}
fn main() : void {
    var c = new Counter(3);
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

    Holder(xs : i64[]) {
        self.data = xs;
    }
}
class Node {
    pub(file) next : Shared<Node>;

    Node(n : Shared<Node>) {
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

    Taker(own start : i64) {
        self.n = start;
    }
}
class Counter {
    n : i64;

    Counter(start : i64) {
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

    Holder(xs : i64[]) {
        self.data = xs;
    }
    Holder(seed : i64) {
        self.data = new i64[1];
        self.data[0] = seed;
    }
}
fn main() : void {
    var buf : i64[] = new i64[2];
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
                matches!(f.kind, HirFunctionKind::Constructor { class: c, .. } if c == holder)
            })
            .map(|(at, _)| u32::try_from(at).expect("a function table smaller than u32::MAX"))
            .collect();
        fids.sort_unstable();
        assert_eq!(fids.len(), 2, "the guard class declares two constructors");
        let (parks, fills) = (fids[0], fids[1]);
        assert_eq!(
            facts.ctor_keep_of_fid(FunctionId::new(parks), 0),
            Keep::Sole
        );
        assert!(!facts.ctor_keep_of_fid(FunctionId::new(fills), 0).retains());
    }

    /// The rung of a declared convention on a plain function, read off the
    /// signature only where the body settled nothing.
    #[test]
    fn test_keep_of_reads_a_declared_own_as_sole_and_a_read_as_nothing() {
        let src = "fn take(own xs : i64[]) : void {
    var n : i64 = xs.length;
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
class Box { pub(file) n : i64; Box(v : i64) { self.n = v; } }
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

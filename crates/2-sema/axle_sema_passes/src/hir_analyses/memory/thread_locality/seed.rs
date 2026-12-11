//! The `escaping` seed sources — every `Spawn` site and every
//! body-less `extern "C"` function's signature — plus the class-field-graph
//! closure that propagates a seed through owned/shared fields. See
//! [`super`] for the algorithm overview.
//!
//! A type annotation names what a value is **declared** as, and the object
//! behind it may be more: a value typed by a trait is an instance of some
//! class implementing it, a value typed by a class may be an instance of a
//! subclass. Those concrete classes carry fields the declared type does not
//! have, so every class that escapes brings with it every class an instance
//! declared as it may be ([`DynamicTypes`]) — at the seeds and along the field
//! graph alike. Reading the declared type alone leaves a `Shared<T>` held by an
//! implementer on the plain count while two threads use it.
//!
//! Every class that enters the set arrives with the first [`EscapeCause`] that
//! put it there. Seeds and the closure only ever *add* to the set; the cause is
//! bookkeeping beside it and no step reads it back to decide.

use std::collections::{HashMap, HashSet};

use axle_hir_core::ids::{FunctionId, TypeId};
use axle_hir_core::ty::HirType;
use axle_hir_core::verdict::SpawnRuntime;

use axle_hir::expr::{HirCallTarget, HirExpr, HirExprKind};
use axle_hir::program::{HirProgram, HirTypeDef};
use axle_hir::visitor::{walk_hir_expr, HirVisit};

use axle_sema_facts::ownership::retention::OwnershipFacts;

use axle_sema_kernel::dataflow;
use axle_sema_ownership::reach::Reach;

use super::cause::EscapeCause;
use crate::hir_analyses::thread_locality::{
    collect_nested_class_ids, collect_shared_weak_class_ids, type_fields,
};

/// `declared type → the concrete types an instance declared as it may be`.
///
/// Three edges, each read off a declaration: a class under each class of its
/// `base` chain, a type under each trait it lists, and a trait under each trait
/// it extends. The dispatch rows add the implementers a declaration does not
/// list itself — the box a value type is wrapped in to stand behind a trait.
#[derive(Default)]
pub(super) struct DynamicTypes {
    instances: Reach<TypeId>,
}

impl DynamicTypes {
    /// The relation for every type `program` declares.
    pub(super) fn of(program: &HirProgram) -> Self {
        let mut instances = Reach::new();
        for (id, def) in &program.types {
            for base in program.base_chain(*id) {
                instances.record(base, [*id]);
            }
            for declared in declared_above(def) {
                instances.record(*declared, [*id]);
            }
        }
        for (iface, implementer) in program.trait_dispatch_rows.keys() {
            instances.record(*iface, [*implementer]);
        }
        Self { instances }
    }

    /// `declared`, then every concrete type an instance declared as it may be.
    fn of_declared(&self, declared: TypeId) -> HashSet<TypeId> {
        self.instances.closure_of([declared])
    }
}

/// The traits `def` lists: the ones a type implements, or the ones a trait
/// extends. A value of `def` may stand wherever one of them is declared.
fn declared_above(def: &HirTypeDef) -> &[TypeId] {
    match def {
        HirTypeDef::Class { traits, .. } | HirTypeDef::Exception { traits, .. } => traits,
        HirTypeDef::Struct { implements, .. } | HirTypeDef::Enum { implements, .. } => implements,
        HirTypeDef::Trait { extends, .. } => extends,
        HirTypeDef::Alias { .. } => &[],
    }
}

/// The working state of the seeding: the classes that escape, the classes the
/// field-graph closure has reached, the classes still to explore, and why each
/// escaping class is escaping.
#[derive(Default)]
pub(super) struct EscapeSeeds {
    /// What an instance declared as each type may be.
    dynamic: DynamicTypes,
    /// Every class that can reach another thread. Grows only.
    pub(super) escaping: HashSet<TypeId>,
    /// Every class already queued for the field-graph closure.
    pub(super) reachable: HashSet<TypeId>,
    /// The classes queued and not yet explored.
    pub(super) worklist: Vec<TypeId>,
    /// The first cause filed for each escaping class.
    pub(super) causes: HashMap<TypeId, EscapeCause>,
}

impl EscapeSeeds {
    /// The seeds of `program`, empty, knowing what each declared type may be.
    pub(super) fn for_program(program: &HirProgram) -> Self {
        Self {
            dynamic: DynamicTypes::of(program),
            ..Self::default()
        }
    }

    /// Record `declared` as escaping, with every concrete class an instance
    /// declared as it may be, and queue each newly discovered one for the
    /// field-graph closure. The single mutator every seed / closure step
    /// funnels through, so "escaping" and "reachable but not yet explored"
    /// can never drift apart.
    fn seed_class(&mut self, declared: TypeId, cause: EscapeCause) {
        for id in self.dynamic.of_declared(declared) {
            let cause = match id == declared {
                true => cause,
                false => EscapeCause::InstanceOf { declared },
            };
            self.escaping.insert(id);
            self.causes.entry(id).or_insert(cause);
            if self.reachable.insert(id) {
                self.worklist.push(id);
            }
        }
    }

    /// [`Self::seed_class`] for a type annotation: seed **every** class nested
    /// in `ty` (through the pointer / array wrappers and the `Tuple` / `Future`
    /// composites — see [`collect_nested_class_ids`]), so a spawn argument or a
    /// signature slot of type `(Shared<D>, own E)` escapes both `D` and `E`,
    /// not just a single peeled class. A non-class shape seeds nothing.
    fn seed_ty(&mut self, ty: &HirType, cause: EscapeCause) {
        let mut ids = Vec::new();
        collect_nested_class_ids(ty, &mut ids);
        for id in ids {
            self.seed_class(id, cause);
        }
    }
}

/// The launch a seed walk is inside: where it is, and by which door.
#[derive(Clone, Copy)]
struct Launch {
    function: FunctionId,
    runtime: SpawnRuntime,
}

/// Seed every param / return / owning-class of `fid`'s signature — the
/// "what does this callee expose to the new thread" half of a spawn seed.
fn seed_from_function(
    program: &HirProgram,
    fid: FunctionId,
    launch: Launch,
    seeds: &mut EscapeSeeds,
) {
    let Some(f) = program.try_function(fid) else {
        return;
    };
    let cause = EscapeCause::LaunchedSignature {
        function: launch.function,
        launch: launch.runtime,
        callee: fid,
    };
    for p in &f.params {
        seeds.seed_ty(&p.ty, cause);
    }
    seeds.seed_ty(&f.return_type, cause);
    if let Some(class) = f.kind.class() {
        seeds.seed_class(class, cause);
    }
}

/// Every body-less `extern "C"` function is a thread channel this analysis cannot
/// see through (the runtime side may hand the value to an OS thread the
/// HIR has no view of) — conservatively escape its whole signature.
pub(super) fn seed_native_functions(program: &HirProgram, seeds: &mut EscapeSeeds) {
    for f in program.functions.iter().filter(|f| f.is_native) {
        let cause = EscapeCause::NativeSignature { function: f.id };
        for p in &f.params {
            seeds.seed_ty(&p.ty, cause);
        }
        seeds.seed_ty(&f.return_type, cause);
    }
}

/// Walk every function body for a `Spawn` node and seed its target's
/// signature plus the spawned argument's own static types.
pub(super) fn seed_spawn_sites(
    program: &HirProgram,
    ownership: &OwnershipFacts,
    seeds: &mut EscapeSeeds,
) {
    for f in &program.functions {
        let mut walker = SpawnWalker {
            program,
            ownership,
            seeds: &mut *seeds,
            function: f.id,
        };
        walker.visit_block(&f.body);
    }
}

/// One body walk over every `Spawn` node — the only variant this analysis
/// needs a fresh HIR walk for (every other seed reads a table sema already
/// built). Mirrors `hir_analyses::address_taken`'s `SpawnScanner`.
struct SpawnWalker<'p> {
    program: &'p HirProgram,
    ownership: &'p OwnershipFacts,
    seeds: &'p mut EscapeSeeds,
    /// The function whose body is being walked.
    function: FunctionId,
}

impl HirVisit for SpawnWalker<'_> {
    fn visit_expr(&mut self, expr: &HirExpr) {
        if let HirExprKind::Spawn(spawn) = &expr.kind {
            let launch = Launch {
                function: self.function,
                runtime: spawn.runtime,
            };
            let cause = EscapeCause::LaunchArgument {
                function: launch.function,
                launch: launch.runtime,
            };
            for arg in spawn_call_args(&spawn.call) {
                self.seeds.seed_ty(&arg.ty, cause);
            }
            seed_spawn_target(
                self.program,
                self.ownership,
                &spawn.call,
                launch,
                self.seeds,
            );
        }
        walk_hir_expr(self, expr);
    }
}

/// The argument list a `spawn` handed to its callee/allocation, or empty
/// for a shape sema's spawn checks (E0710-E0713) already excluded.
///
/// The allocation half goes through [`HirExpr::allocation_args`], not a list
/// of tiers here: a tier such a list missed would seed nothing, silently.
fn spawn_call_args(inner: &HirExpr) -> &[HirExpr] {
    if let HirExprKind::Call(call) = &inner.kind {
        return &call.args;
    }
    inner.allocation_args().unwrap_or(&[])
}

/// Resolve `inner`'s call/allocation target and seed every concrete body's
/// signature — a direct `Function`/`Method` call (via
/// [`OwnershipFacts::resolve`]), a virtual/trait dispatch (every concrete
/// override in `trait_dispatch_rows`), an explicit `Constructor` target, or a
/// `spawn new Class(args)` allocation (recovered via
/// [`HirExpr::allocation_ctor_type`] — it lowers directly to a `HeapAlloc`,
/// never a `Call`).
fn seed_spawn_target(
    program: &HirProgram,
    ownership: &OwnershipFacts,
    inner: &HirExpr,
    launch: Launch,
    seeds: &mut EscapeSeeds,
) {
    if let HirExprKind::Call(call) = &inner.kind {
        match &call.target {
            HirCallTarget::TraitMethod {
                trait_id,
                method_index,
            } => {
                for ((iface, _class), row) in &program.trait_dispatch_rows {
                    if iface != trait_id {
                        continue;
                    }
                    if let Some(&fid) = row.get(*method_index as usize) {
                        seed_from_function(program, fid, launch, seeds);
                    }
                }
            }
            _ => {
                if let Some(raw) = ownership.resolve(&call.target) {
                    seed_from_function(program, FunctionId::new(raw), launch, seeds);
                }
            }
        }
        return;
    }
    // The constructor sema resolved for this site, read off the node: a
    // by-class lookup names only the first of an overloaded set, and the one
    // this site runs is the one whose signature has to escape. `None` means the
    // class chain registers no constructor, so there is no signature to seed.
    if let Some(fid) = inner.allocation_ctor_fid() {
        seed_from_function(program, fid, launch, seeds);
    }
}

/// The class ids one hop from `class_id`: every class nested in a field of the
/// class and its inherited bases (via [`HirProgram::base_chain`]) or an
/// enum-variant payload — through the pointer / array wrappers and the `Tuple`
/// / `Future` composites ([`collect_nested_class_ids`]) — each with the concrete
/// classes a value declared as it may be. This is the successor relation the
/// reachability taint follows.
fn field_successors(program: &HirProgram, dynamic: &DynamicTypes, class_id: TypeId) -> Vec<u32> {
    let mut declared = Vec::new();
    for base in program.base_chain(class_id) {
        for field in type_fields(program.type_def(base)) {
            collect_nested_class_ids(field.ty, &mut declared);
        }
    }
    declared
        .into_iter()
        .flat_map(|id| dynamic.of_declared(id))
        .map(|id| id.0)
        .collect()
}

/// Close the seeded `escaping` set over the class-field graph. Reachability
/// from the seeded classes is a plain worklist taint over field edges — the
/// shared kernel engine ([`axle_sema_kernel::dataflow::propagate`]) owns that
/// enqueue-once loop, seeded from the pending `worklist`. The
/// `Shared<D>` / `Weak<D>` escape mark is then derived from the reached set:
/// `D` escapes when a reached class holds it through a shared/weak field
/// (inherited fields via [`HirProgram::base_chain`] and enum-variant payloads
/// included) — an edge-local property of the reachable set, not of the path
/// taken to it, so the mark can never drift from the reachability it rides on.
pub(super) fn close_over_field_graph(program: &HirProgram, seeds: &mut EscapeSeeds) {
    let pending: Vec<u32> = seeds.worklist.drain(..).map(|class| class.0).collect();
    let reached = dataflow::propagate(pending, |raw| {
        field_successors(program, &seeds.dynamic, TypeId::new(raw))
    });

    for &raw in &reached {
        for base in program.base_chain(TypeId::new(raw)) {
            for (index, field) in type_fields(program.type_def(base)).iter().enumerate() {
                // Every class under a `Shared` / `Weak` layer in the field co-owns a block
                // reachable from this escaping class — through pointer / array wrappers and
                // the `Tuple` / `Future` composites. A single-class peel would
                // promote a nested `Shared<D>` to a non-atomic count shared across threads.
                let mut shared = Vec::new();
                collect_shared_weak_class_ids(field.ty, &mut shared);
                for declared in shared {
                    // The handle co-owns whatever the object really is.
                    for class in seeds.dynamic.of_declared(declared) {
                        seeds.escaping.insert(class);
                        seeds
                            .causes
                            .entry(class)
                            .or_insert_with(|| EscapeCause::SharedField {
                                owner: base,
                                field: index,
                            });
                    }
                }
            }
        }
    }

    seeds.reachable.extend(reached.into_iter().map(TypeId::new));
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use axle_diagnostics::Span;
    use axle_hir_core::naming::Visibility;
    use axle_hir_core::ty::HirType;

    use axle_hir::program::{HirField, HirProgram, HirTypeDef};

    use super::{close_over_field_graph, EscapeSeeds};
    use crate::hir_analyses::thread_locality::cause::EscapeCause;

    fn sp() -> Span {
        Span::new(0, 1)
    }

    fn class_with_fields(name: &str, fields: Vec<HirField>) -> HirTypeDef {
        HirTypeDef::Class {
            name: name.into(),
            base: None,
            traits: Vec::new(),
            fields,
            methods: Vec::new(),
            type_params: Vec::new(),
            type_args: Vec::new(),
            template_id: None,
            span: sp(),
            facts: Default::default(),
        }
    }

    fn field(name: &str, ty: HirType) -> HirField {
        HirField {
            name: name.into(),
            ty,
            span: sp(),
            visibility: Visibility::Public,
        }
    }

    /// Locks the closure on a three-class chain `A ──Shared──▶ B ──own──▶ C`
    /// seeded at `A`. Reachability follows *every* class-typed edge, so all of
    /// `{A, B, C}` join `reachable`; the escape mark fires only on the
    /// `Shared` edge, so `B` joins `escaping` while `C` — reached through an
    /// owned edge — does not. The distinct outcome for `C` proves the escape
    /// mark is edge-local, derived from the reachable set rather than equal to
    /// it.
    #[test]
    fn test_close_over_field_graph_reaches_all_edges_escapes_only_shared() {
        let mut p = HirProgram::new();
        let c = p.push_type(class_with_fields("C", vec![]));
        let b = p.push_type(class_with_fields(
            "B",
            vec![field("c", HirType::HeapOwned(Box::new(HirType::User(c))))],
        ));
        let a = p.push_type(class_with_fields(
            "A",
            vec![field("b", HirType::HeapShared(Box::new(HirType::User(b))))],
        ));

        let mut seeds = EscapeSeeds {
            escaping: HashSet::from([a]),
            reachable: HashSet::from([a]),
            worklist: vec![a],
            ..Default::default()
        };

        close_over_field_graph(&p, &mut seeds);

        assert_eq!(
            seeds.reachable,
            HashSet::from([a, b, c]),
            "every field edge is followed"
        );
        assert_eq!(
            seeds.escaping,
            HashSet::from([a, b]),
            "only the Shared edge escapes"
        );
        assert!(
            !seeds.escaping.contains(&c),
            "C is reachable through an owned edge but never escaping"
        );
        assert!(seeds.worklist.is_empty(), "the seed worklist is drained");
        assert_eq!(
            seeds.causes.get(&b),
            Some(&EscapeCause::SharedField { owner: a, field: 0 }),
            "B escapes through the field edge A.b"
        );
        assert!(
            !seeds.causes.contains_key(&a),
            "a class seeded by the caller carries the caller's cause, not an edge"
        );
    }

    /// A field-graph cycle `A ──Shared──▶ B ──Shared──▶ A` must terminate
    /// (the kernel enqueues each class once) and mark both classes escaping.
    #[test]
    fn test_close_over_field_graph_terminates_on_a_cycle() {
        let mut p = HirProgram::new();
        // Both classes reference each other, so `A` is registered empty to
        // mint its id, then rewritten with the back-edge field once `B` exists.
        let a = p.push_type(class_with_fields("A", vec![]));
        let b = p.push_type(class_with_fields(
            "B",
            vec![field("a", HirType::HeapShared(Box::new(HirType::User(a))))],
        ));
        p.set_type(
            a,
            class_with_fields(
                "A",
                vec![field("b", HirType::HeapShared(Box::new(HirType::User(b))))],
            ),
        );

        let mut seeds = EscapeSeeds {
            escaping: HashSet::from([a]),
            reachable: HashSet::from([a]),
            worklist: vec![a],
            ..Default::default()
        };

        close_over_field_graph(&p, &mut seeds);

        assert_eq!(seeds.reachable, HashSet::from([a, b]));
        assert_eq!(seeds.escaping, HashSet::from([a, b]));
    }
}

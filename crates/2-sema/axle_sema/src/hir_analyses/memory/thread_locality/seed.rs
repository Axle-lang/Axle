//! The `escaping` seed sources — every `Spawn` site and every
//! body-less `extern "C"` function's signature — plus the class-field-graph
//! closure that propagates a seed through owned/shared fields. See
//! [`super`] for the algorithm overview.
//!
//! Every class that enters the set arrives with the first [`EscapeCause`] that
//! put it there. Seeds and the closure only ever *add* to the set; the cause is
//! bookkeeping beside it and no step reads it back to decide.

use std::collections::{HashMap, HashSet};

use axle_hir::visitor::{walk_hir_expr, HirVisit};
use axle_hir::{
    FunctionId, HirCallTarget, HirExpr, HirExprKind, HirProgram, HirType, SpawnRuntime, TypeId,
};

use axle_hir_facts::ownership::retention::OwnershipFacts;
use axle_sema_kernel::dataflow;

use super::cause::EscapeCause;
use crate::hir_analyses::thread_locality::{
    collect_nested_class_ids, collect_shared_weak_class_ids, type_fields,
};

/// The working state of the seeding: the classes that escape, the classes the
/// field-graph closure has reached, the classes still to explore, and why each
/// escaping class is escaping.
#[derive(Default)]
pub(super) struct EscapeSeeds {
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
    /// Record `id` as escaping and, if newly discovered, queue it for the
    /// field-graph closure. The single mutator every seed / closure step
    /// funnels through, so "escaping" and "reachable but not yet explored"
    /// can never drift apart.
    fn seed_class(&mut self, id: TypeId, cause: EscapeCause) {
        self.escaping.insert(id);
        self.causes.entry(id).or_insert(cause);
        if self.reachable.insert(id) {
            self.worklist.push(id);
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

/// The class ids one field-graph hop from `class_id`: every class nested in a
/// field of the class and its inherited bases (via [`HirProgram::base_chain`])
/// or an enum-variant payload — through the pointer / array wrappers and the
/// `Tuple` / `Future` composites ([`collect_nested_class_ids`]). This
/// is the successor relation the reachability taint follows.
fn field_successors(program: &HirProgram, class_id: TypeId) -> Vec<u32> {
    let mut children = Vec::new();
    for base in program.base_chain(class_id) {
        for field in type_fields(program.type_def(base)) {
            collect_nested_class_ids(field.ty, &mut children);
        }
    }
    children.into_iter().map(|id| id.0).collect()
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
    let reached = dataflow::propagate(seeds.worklist.drain(..).map(|class| class.0), |raw| {
        field_successors(program, TypeId::new(raw))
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
                for class in shared {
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

    seeds.reachable.extend(reached.into_iter().map(TypeId::new));
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use axle_diagnostics::Span;
    use axle_hir::{HirField, HirProgram, HirType, HirTypeDef, Visibility};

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

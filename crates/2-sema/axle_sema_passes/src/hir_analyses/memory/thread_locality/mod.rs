//! Thread-locality analysis — which `Shared<T>` classes are **proven** to
//! never cross a `spawn` boundary, and can therefore drop the atomic
//! strong-count traffic (`atomicrmw` + drop-edge `fence`) in favour of a plain
//! load/add/sub/store.
//!
//! ## The fact and its readers
//!
//! A `Shared<T>` counts references so the last one frees. That count is atomic
//! because the object *may* be shared across threads; when the analysis proves
//! a class's objects never leave the spawning thread, the atomics buy nothing
//! and the plain operations are correct.
//!
//! The fact reaches codegen two ways, both derived from the same `thread_local`
//! set so they cannot disagree — the `atomicity` field stamped in place on
//! every [`axle_hir::expr::HirExprKind::RefcountInc`] / `RefcountDec` node and
//! [`axle_hir_core::verdict::ArrayElementCleanup::RefcountDec`] slot cleanup
//! ([`stamp::stamp_atomicity`]), and `HirProgram::thread_local_shared_classes`
//! for the handful of sites with no HIR refcount node to stamp.
//!
//! ## Why per-class
//!
//! The verdict is per-**class**, not per-allocation, so aliasing / reassignment
//! can never make one site inc atomically and another not — the two spellings
//! of one object would then disagree on its count.
//!
//! A class is disqualified the moment any of its objects can be reached from
//! two threads.
//!
//! ## The seeding walk
//!
//! [`seed`] descends the field graph of every class reachable from a `spawn`,
//! including the composite carriers (`Tuple` / `Task` / `Future`) a `Shared<T>`
//! can travel inside, so a class held only through one of those is still seen.
//!
//! A reached type brings every concrete class a value declared as it may be:
//! the declarers of a trait, the subclasses of a class. They hold fields the
//! declared type does not show.
//!
//! A global is no seed: it is a folded constant (a non-constant initialiser is
//! E0720, held by `tests/samples/compile_fail/globals/class_object_in_a_global_is_refused.axle`),
//! so none holds a handle another thread could reach. The day one can, it is
//! seeded here first.
//!
//! Anything not reached stays non-thread-local by default — the conservative
//! direction is "keep the atomics", never "drop a needed one": a missed
//! disqualification would be a data race, a missed promotion only costs a
//! needless atomic.
//!
//! Entry: a whole `HirProgram` with `trait_dispatch_rows` filled (the analysis
//! reads it to resolve a `spawn`-through-a-trait-typed-receiver dispatch to
//! every concrete override).
//!
//! Exit: the two stamps above.

mod cause;
mod field_types;
mod run;
mod seed;
mod stamp;

pub(in crate::hir_analyses) use field_types::{
    collect_nested_class_ids, collect_shared_weak_class_ids, type_field_types, type_fields,
};
pub(crate) use run::run;

#[cfg(test)]
mod tests {
    use axle_common::OwnershipKind;
    use axle_diagnostics::Span;
    use axle_hir_core::ids::{FunctionId, HirNodeId, ParamId, TypeId};
    use axle_hir_core::naming::Visibility;
    use axle_hir_core::positions::TraitMethodIndex;
    use axle_hir_core::ty::{ArraySize, FnAbi, HirType};
    use axle_hir_core::verdict::HirFunctionKind;

    use axle_hir::expr::{HirCallExpr, HirCallTarget, HirExpr, HirExprKind, HirSpawn};
    use axle_hir::program::{HirField, HirFunction, HirParameter, HirProgram, HirTypeDef};
    use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind};

    use super::*;

    fn sp() -> Span {
        Span::new(0, 1)
    }

    fn class_def(name: &str, fields: Vec<HirField>) -> HirTypeDef {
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

    fn heap_shared_field(name: &str, class: TypeId) -> HirField {
        HirField {
            name: name.into(),
            ty: HirType::HeapShared(Box::new(HirType::User(class))),
            span: sp(),
            visibility: Visibility::Public,
        }
    }

    fn param(name: &str, ty: HirType) -> HirParameter {
        HirParameter {
            id: ParamId::new(0),
            name: name.into(),
            ty,
            ownership: OwnershipKind::Borrowed,
            span: sp(),
            container_move: Default::default(),
            rc_convention: Default::default(),
            body_keep: Default::default(),
            nullability: Default::default(),
            passing: Default::default(),
            slot_class: Default::default(),
            abi_attrs: Default::default(),
            ..Default::default()
        }
    }

    fn leaf_fn(id: u32, name: &str, params: Vec<HirParameter>) -> HirFunction {
        HirFunction {
            id: FunctionId::new(id),
            name: name.into(),
            kind: HirFunctionKind::Free,
            params,
            body: HirBlock::new(vec![], sp()),
            span: sp(),
            ..Default::default()
        }
    }

    #[test]
    fn test_thread_locality_no_spawn_no_native_promotes_the_class() {
        // A `Shared<Node>` graph with no spawn anywhere and a refcount site
        // naming `Node` (the universe) must be promoted — nothing ever
        // hands it to another thread.
        let mut p = HirProgram::new();
        let node = p.push_type(class_def("Node", vec![]));
        let inc = HirExpr::new(
            HirNodeId::new(0),
            sp(),
            HirType::HeapShared(Box::new(HirType::User(node))),
            HirExprKind::RefcountInc {
                nullability: Default::default(),
                class_id: Some(node),
                atomicity: Default::default(),
                inner: Box::new(HirExpr::new(
                    HirNodeId::new(1),
                    sp(),
                    HirType::HeapShared(Box::new(HirType::User(node))),
                    HirExprKind::NullLiteral,
                )),
            },
        );
        p.push_function(HirFunction {
            id: FunctionId::new(0),
            name: "main".into(),
            body: HirBlock::new(vec![HirStmt::new(HirStmtKind::Expression(inc), sp())], sp()),
            span: sp(),
            ..Default::default()
        });

        run(&mut p);
        assert!(p.thread_local_shared_classes.contains(&node));
    }

    #[test]
    fn test_thread_locality_spawn_argument_class_is_escaping() {
        // `spawn worker(shared_node)` hands `Node`'s `Shared` handle to a
        // new OS thread — it must stay on the atomic path.
        let mut p = HirProgram::new();
        let node = p.push_type(class_def("Node", vec![]));
        let worker = p.push_function(leaf_fn(
            0,
            "worker",
            vec![param(
                "n",
                HirType::HeapShared(Box::new(HirType::User(node))),
            )],
        ));
        let arg = HirExpr::new(
            HirNodeId::new(0),
            sp(),
            HirType::HeapShared(Box::new(HirType::User(node))),
            HirExprKind::NullLiteral,
        );
        let call = HirExpr::new(
            HirNodeId::new(1),
            sp(),
            HirType::Unit,
            HirExprKind::Call(HirCallExpr {
                target: HirCallTarget::Function(worker),
                args: vec![arg],
                callee_span: sp(),
                effect: Default::default(),
            }),
        );
        let spawn = HirExpr::new(
            HirNodeId::new(2),
            sp(),
            HirType::Future(Box::new(HirType::Unit)),
            HirExprKind::Spawn(HirSpawn::task(Box::new(call))),
        );
        // A `RefcountInc` site elsewhere in the program puts `Node` in the
        // universe — otherwise the assertion below would pass trivially
        // regardless of whether the spawn-escaping logic ran at all.
        let inc = HirExpr::new(
            HirNodeId::new(3),
            sp(),
            HirType::HeapShared(Box::new(HirType::User(node))),
            HirExprKind::RefcountInc {
                nullability: Default::default(),
                class_id: Some(node),
                atomicity: Default::default(),
                inner: Box::new(HirExpr::new(
                    HirNodeId::new(4),
                    sp(),
                    HirType::HeapShared(Box::new(HirType::User(node))),
                    HirExprKind::NullLiteral,
                )),
            },
        );
        p.push_function(HirFunction {
            id: FunctionId::new(1),
            name: "main".into(),
            body: HirBlock::new(
                vec![
                    HirStmt::new(HirStmtKind::Expression(spawn), sp()),
                    HirStmt::new(HirStmtKind::Expression(inc), sp()),
                ],
                sp(),
            ),
            span: sp(),
            ..Default::default()
        });

        run(&mut p);
        assert!(
            !p.thread_local_shared_classes.contains(&node),
            "a class passed across spawn must stay atomic"
        );
    }

    #[test]
    fn test_thread_locality_reachable_via_field_graph_is_escaping() {
        // `Container` escapes via spawn; its `Shared<Node>` field must
        // escape too, even though `Node` itself is never spawned directly.
        let mut p = HirProgram::new();
        let node = p.push_type(class_def("Node", vec![]));
        let container = p.push_type(class_def(
            "Container",
            vec![heap_shared_field("child", node)],
        ));
        let worker = p.push_function(leaf_fn(
            0,
            "worker",
            vec![param(
                "c",
                HirType::HeapOwned(Box::new(HirType::User(container))),
            )],
        ));
        let call = HirExpr::new(
            HirNodeId::new(0),
            sp(),
            HirType::Unit,
            HirExprKind::Call(HirCallExpr {
                target: HirCallTarget::Function(worker),
                args: vec![],
                callee_span: sp(),
                effect: Default::default(),
            }),
        );
        let spawn = HirExpr::new(
            HirNodeId::new(1),
            sp(),
            HirType::Future(Box::new(HirType::Unit)),
            HirExprKind::Spawn(HirSpawn::task(Box::new(call))),
        );
        p.push_function(HirFunction {
            id: FunctionId::new(1),
            name: "main".into(),
            body: HirBlock::new(
                vec![HirStmt::new(HirStmtKind::Expression(spawn), sp())],
                sp(),
            ),
            span: sp(),
            ..Default::default()
        });

        run(&mut p);
        assert!(
            !p.thread_local_shared_classes.contains(&node),
            "Node is reachable through Container's Shared<Node> field, so it must escape too"
        );
        assert!(!p.thread_local_shared_classes.contains(&container));
    }

    #[test]
    fn test_thread_locality_native_param_class_is_escaping() {
        // A `extern "C" fn` parameter is the FFI thread channel this analysis
        // cannot see through — the class stays conservatively atomic.
        let mut p = HirProgram::new();
        let node = p.push_type(class_def("Node", vec![]));
        p.push_function(HirFunction {
            id: FunctionId::new(0),
            name: "native_sink".into(),
            is_native: true,
            params: vec![param(
                "n",
                HirType::HeapShared(Box::new(HirType::User(node))),
            )],
            body: HirBlock::new(vec![], sp()),
            span: sp(),
            ..Default::default()
        });
        let inc = HirExpr::new(
            HirNodeId::new(0),
            sp(),
            HirType::HeapShared(Box::new(HirType::User(node))),
            HirExprKind::RefcountInc {
                nullability: Default::default(),
                class_id: Some(node),
                atomicity: Default::default(),
                inner: Box::new(HirExpr::new(
                    HirNodeId::new(1),
                    sp(),
                    HirType::HeapShared(Box::new(HirType::User(node))),
                    HirExprKind::NullLiteral,
                )),
            },
        );
        p.push_function(HirFunction {
            id: FunctionId::new(1),
            name: "main".into(),
            body: HirBlock::new(vec![HirStmt::new(HirStmtKind::Expression(inc), sp())], sp()),
            span: sp(),
            ..Default::default()
        });

        run(&mut p);
        assert!(!p.thread_local_shared_classes.contains(&node));
    }

    #[test]
    fn test_thread_locality_class_never_refcounted_is_not_in_universe() {
        // A class with no `RefcountInc`/`RefcountDec`/`SharedAlloc`/field
        // site anywhere is outside the universe — never promoted (a no-op
        // either way, since codegen never looks it up).
        let mut p = HirProgram::new();
        let unrelated = p.push_type(class_def("Unrelated", vec![]));
        p.push_function(leaf_fn(0, "main", vec![]));

        run(&mut p);
        assert!(!p.thread_local_shared_classes.contains(&unrelated));
    }

    fn user(id: u32) -> HirType {
        HirType::User(TypeId::new(id))
    }

    /// Test shim: `true` when `ty` co-owns a `Shared`/`Weak` block, read off
    /// [`collect_shared_weak_class_ids`] (the collector that replaced the old
    /// single-class predicate).
    fn has_shared(ty: &HirType) -> bool {
        let mut ids = Vec::new();
        collect_shared_weak_class_ids(ty, &mut ids);
        !ids.is_empty()
    }

    fn shared_ids(ty: &HirType) -> Vec<TypeId> {
        let mut ids = Vec::new();
        collect_shared_weak_class_ids(ty, &mut ids);
        ids
    }

    fn nested_ids(ty: &HirType) -> Vec<TypeId> {
        let mut ids = Vec::new();
        collect_nested_class_ids(ty, &mut ids);
        ids
    }

    /// A `Shared<D>` nested in a `Tuple` field must be seen by
    /// BOTH collectors: a single-class peel returns `None` for a tuple, so
    /// `D` would drop from the escape closure and be wrongly promoted to a
    /// non-atomic count it shares across a `spawn` boundary (a torn count →
    /// double free).
    #[test]
    fn test_collect_shared_weak_through_tuple_element_finds_class() {
        let ty = HirType::Tuple(vec![HirType::HeapShared(Box::new(user(3))), HirType::I32].into());
        assert_eq!(shared_ids(&ty), vec![TypeId::new(3)]);
        assert!(nested_ids(&ty).contains(&TypeId::new(3)));
    }

    /// A `Future<Shared<D>>` field holds a handle whose result co-owns `D` — a
    /// real escape edge the single-class peel also dropped.
    #[test]
    fn test_collect_shared_weak_through_future_result_finds_class() {
        let ty = HirType::Future(Box::new(HirType::HeapShared(Box::new(user(5)))));
        assert_eq!(shared_ids(&ty), vec![TypeId::new(5)]);
    }

    /// `Future<own Shared<D>>` — the composite-then-wrapper nesting must peel
    /// fully to `D`.
    #[test]
    fn test_collect_shared_weak_through_future_owned_shared_finds_class() {
        let ty = HirType::Future(Box::new(HirType::HeapOwned(Box::new(HirType::HeapShared(
            Box::new(user(8)),
        )))));
        assert_eq!(shared_ids(&ty), vec![TypeId::new(8)]);
    }

    /// The reachability collector descends a tuple's *every* element (both a
    /// `Shared<D>` and a plain `own E`), so both continue the field-graph taint.
    #[test]
    fn test_collect_nested_class_ids_tuple_yields_all_elements() {
        let ty = HirType::Tuple(
            vec![
                HirType::HeapShared(Box::new(user(1))),
                HirType::HeapOwned(Box::new(user(2))),
            ]
            .into(),
        );
        let ids = nested_ids(&ty);
        assert!(ids.contains(&TypeId::new(1)) && ids.contains(&TypeId::new(2)));
    }

    /// A `Function`-typed field is NOT a value carrier: a stored fn/closure
    /// holds no instance per signature type, so neither collector descends it
    /// (a captured `Shared` lives in the closure's separate env class).
    #[test]
    fn test_collect_shared_weak_does_not_descend_function_signature() {
        let sig = axle_hir_core::ty::FunctionSig {
            params: vec![HirType::HeapShared(Box::new(user(4)))],
            return_type: Box::new(HirType::Unit),
            is_variadic: false,
            abi: FnAbi::Axle,
        };
        let ty = HirType::Function(sig);
        assert!(shared_ids(&ty).is_empty());
        assert!(nested_ids(&ty).is_empty());
    }

    #[test]
    fn test_contains_shared_or_weak_bare_shared_is_true() {
        assert!(has_shared(&HirType::HeapShared(Box::new(user(0)))));
    }

    #[test]
    fn test_contains_shared_or_weak_bare_weak_is_true() {
        assert!(has_shared(&HirType::HeapWeak(Box::new(user(0)))));
    }

    /// The wrapper chain must be peeled: an `own Shared<D>` field still holds a
    /// shared block. A check that only matched the outermost layer would miss
    /// every wrapped field and wrongly promote `D`.
    #[test]
    fn test_contains_shared_or_weak_through_owned_wrapper_is_true() {
        let ty = HirType::HeapOwned(Box::new(HirType::HeapShared(Box::new(user(0)))));
        assert!(has_shared(&ty));
    }

    #[test]
    fn test_contains_shared_or_weak_through_nullable_wrapper_is_true() {
        let ty = HirType::Nullable(Box::new(HirType::HeapShared(Box::new(user(0)))));
        assert!(has_shared(&ty));
    }

    #[test]
    fn test_contains_shared_or_weak_through_borrow_wrapper_is_true() {
        let ty = HirType::Borrow(Box::new(HirType::HeapWeak(Box::new(user(0)))));
        assert!(has_shared(&ty));
    }

    /// One array level is peeled: a `Shared<D>[]` field owns a shared block per
    /// slot, so `D` is reachable through it.
    #[test]
    fn test_contains_shared_or_weak_through_array_element_is_true() {
        let ty = HirType::Array {
            elem: Box::new(HirType::HeapShared(Box::new(user(0)))),
            size: ArraySize::Dynamic,
        };
        assert!(has_shared(&ty));
    }

    /// The excluding direction on the same shape family: an `own D` field is a
    /// unique owner with no refcount traffic. If this read `true` the universe
    /// would swallow every owned field's class.
    #[test]
    fn test_contains_shared_or_weak_owned_class_is_false() {
        assert!(!has_shared(&HirType::HeapOwned(Box::new(user(0)))));
    }

    #[test]
    fn test_contains_shared_or_weak_bare_class_is_false() {
        assert!(!has_shared(&user(0)));
    }

    #[test]
    fn test_contains_shared_or_weak_scalar_is_false() {
        assert!(!has_shared(&HirType::I32));
        assert!(!has_shared(&HirType::String));
    }

    /// An array of plain classes carries no shared layer — the array arm must
    /// peel to the element and answer on IT, not on the array-ness.
    #[test]
    fn test_contains_shared_or_weak_array_of_owned_is_false() {
        let ty = HirType::Array {
            elem: Box::new(HirType::HeapOwned(Box::new(user(0)))),
            size: ArraySize::Dynamic,
        };
        assert!(!has_shared(&ty));
    }

    #[test]
    fn test_type_field_types_class_yields_its_field_types() {
        let def = class_def("C", vec![heap_shared_field("a", TypeId::new(0))]);
        let tys = type_field_types(&def);
        assert_eq!(tys.len(), 1);
        assert!(has_shared(tys[0]));
    }

    /// An enum's field graph lives in its VARIANT payloads, flattened. A
    /// `Shared<D>` smuggled into a payload is a real reachability edge — an
    /// empty answer here would leave `D` wrongly promotable.
    #[test]
    fn test_type_field_types_enum_flattens_variant_payloads() {
        let def = HirTypeDef::Enum {
            name: "E".into(),
            backing: HirType::I32,
            variants: vec![
                axle_hir::program::HirEnumVariant {
                    name: "A".into(),
                    fields: vec![HirType::HeapShared(Box::new(user(0)))],
                    discriminant: 0,
                    span: sp(),
                },
                axle_hir::program::HirEnumVariant {
                    name: "B".into(),
                    fields: vec![HirType::I32],
                    discriminant: 1,
                    span: sp(),
                },
            ],
            traits: vec![],
            methods: vec![],
            span: sp(),
        };
        let tys = type_field_types(&def);
        assert_eq!(tys.len(), 2, "both variants' payloads are flattened in");
        assert!(tys.iter().any(|t| has_shared(t)));
    }

    /// A trait carries no field/payload shape, so it contributes no edge. The
    /// empty arm is the correct answer, not an oversight.
    #[test]
    fn test_type_field_types_trait_is_empty() {
        let def = HirTypeDef::Trait {
            name: "T".into(),
            type_params: vec![],
            methods: vec![],
            extends: vec![],
            span: sp(),
        };
        assert!(type_field_types(&def).is_empty());
    }

    #[test]
    fn test_type_field_types_class_without_fields_is_empty() {
        assert!(type_field_types(&class_def("C", vec![])).is_empty());
    }

    /// The pass is documented idempotent — recomputed from scratch each run.
    /// A stale class surviving a rerun would emit a plain refcount on a class a
    /// newly-added `spawn` has since made escaping.
    #[test]
    fn test_thread_locality_rerun_clears_a_stale_class() {
        let mut p = HirProgram::new();
        let unrelated = p.push_type(class_def("Unrelated", vec![]));
        p.push_function(leaf_fn(0, "main", vec![]));
        p.thread_local_shared_classes.insert(unrelated);

        run(&mut p);
        assert!(!p.thread_local_shared_classes.contains(&unrelated));
    }

    /// `main` spawns `worker(c: Container)` while holding a refcount site on
    /// `Node`, which `Container` reaches through a `Shared` field. Returns the
    /// program with the classes `(node, container)`.
    fn program_spawning_a_container_holding_a_shared_node() -> (HirProgram, TypeId, TypeId) {
        let mut p = HirProgram::new();
        let node = p.push_type(class_def("Node", vec![]));
        let container = p.push_type(class_def(
            "Container",
            vec![heap_shared_field("child", node)],
        ));
        let worker = p.push_function(leaf_fn(
            0,
            "worker",
            vec![param(
                "c",
                HirType::HeapOwned(Box::new(HirType::User(container))),
            )],
        ));
        let call = HirExpr::new(
            HirNodeId::new(0),
            sp(),
            HirType::Unit,
            HirExprKind::Call(HirCallExpr {
                target: HirCallTarget::Function(worker),
                args: vec![],
                callee_span: sp(),
                effect: Default::default(),
            }),
        );
        let spawn = HirExpr::new(
            HirNodeId::new(1),
            sp(),
            HirType::Future(Box::new(HirType::Unit)),
            HirExprKind::Spawn(HirSpawn::task(Box::new(call))),
        );
        let inc = HirExpr::new(
            HirNodeId::new(2),
            sp(),
            HirType::HeapShared(Box::new(HirType::User(node))),
            HirExprKind::RefcountInc {
                nullability: Default::default(),
                class_id: Some(node),
                atomicity: Default::default(),
                inner: Box::new(HirExpr::new(
                    HirNodeId::new(3),
                    sp(),
                    HirType::HeapShared(Box::new(HirType::User(node))),
                    HirExprKind::NullLiteral,
                )),
            },
        );
        p.push_function(HirFunction {
            id: FunctionId::new(1),
            name: "main".into(),
            body: HirBlock::new(
                vec![
                    HirStmt::new(HirStmtKind::Expression(spawn), sp()),
                    HirStmt::new(HirStmtKind::Expression(inc), sp()),
                ],
                sp(),
            ),
            span: sp(),
            ..Default::default()
        });
        (p, node, container)
    }

    /// The refusal on `Node` names the field edge that closed it over, not just
    /// "an instance can reach another thread".
    #[test]
    fn test_thread_locality_refusal_names_the_field_edge_that_escaped_the_class() {
        let (mut p, _, _) = program_spawning_a_container_holding_a_shared_node();
        let recording = axle_sema_decisions::recorder().expect("a fresh thread is not recording");
        run(&mut p);
        let log = recording.take();
        let refusal = log
            .iter()
            .find(|d| {
                d.subject == axle_sema_decisions::Subject::RefcountAtomicity
                    && d.outcome
                        == axle_sema_decisions::Outcome::Declined(
                            axle_sema_decisions::Blocker::EscapesFrame,
                        )
            })
            .expect("the escaping class files a refusal at its refcount site");
        assert!(
            refusal.detail.contains("`Container.child` holds `Node`"),
            "the detail must name the field edge, got: {}",
            refusal.detail
        );
        assert!(
            refusal.detail.contains("`Container` is reachable"),
            "the detail must say why the owner crosses a thread, got: {}",
            refusal.detail
        );
    }

    /// A class that is itself a spawned parameter is blamed on the launch, naming the
    /// function the launch sits in and the callee it runs.
    #[test]
    fn test_thread_locality_refusal_names_the_launch_that_seeded_the_class() {
        let (mut p, node, container) = program_spawning_a_container_holding_a_shared_node();
        let inc_on_container = HirExpr::new(
            HirNodeId::new(9),
            sp(),
            HirType::HeapShared(Box::new(HirType::User(container))),
            HirExprKind::RefcountInc {
                nullability: Default::default(),
                class_id: Some(container),
                atomicity: Default::default(),
                inner: Box::new(HirExpr::new(
                    HirNodeId::new(10),
                    sp(),
                    HirType::HeapShared(Box::new(HirType::User(container))),
                    HirExprKind::NullLiteral,
                )),
            },
        );
        p.functions[1].body.stmts.push(HirStmt::new(
            HirStmtKind::Expression(inc_on_container),
            sp(),
        ));
        let recording = axle_sema_decisions::recorder().expect("a fresh thread is not recording");
        run(&mut p);
        let log = recording.take();
        let refusal = log
            .iter()
            .find(|d| d.node == Some(HirNodeId::new(9)))
            .expect("the seeded class files a refusal at its refcount site");
        assert!(
            refusal
                .detail
                .contains("`Container` is in the signature of `worker`, which a `spawn` launch in `main` runs"),
            "the detail must name the launch and the callee, got: {}",
            refusal.detail
        );
        assert!(!p.thread_local_shared_classes.contains(&node));
    }

    /// Wording a cause must not move a verdict: the same program yields the same
    /// thread-local set whether or not a journal is being kept.
    #[test]
    fn test_thread_locality_stamp_is_unchanged_by_recording() {
        let (mut quiet, _, _) = program_spawning_a_container_holding_a_shared_node();
        run(&mut quiet);

        let (mut noisy, _, _) = program_spawning_a_container_holding_a_shared_node();
        let recording = axle_sema_decisions::recorder().expect("a fresh thread is not recording");
        run(&mut noisy);
        drop(recording);

        assert_eq!(
            quiet.thread_local_shared_classes,
            noisy.thread_local_shared_classes
        );
    }

    // ── what a declared type may really be ────────────────────────────────

    /// A class named `name`, deriving from `base` and listing `traits`.
    fn class_under(
        name: &str,
        base: Option<TypeId>,
        traits: Vec<TypeId>,
        fields: Vec<HirField>,
    ) -> HirTypeDef {
        HirTypeDef::Class {
            name: name.into(),
            base,
            traits,
            fields,
            methods: Vec::new(),
            type_params: Vec::new(),
            type_args: Vec::new(),
            template_id: None,
            span: sp(),
            facts: Default::default(),
        }
    }

    fn trait_def(name: &str, extends: Vec<TypeId>) -> HirTypeDef {
        HirTypeDef::Trait {
            name: name.into(),
            type_params: Vec::new(),
            methods: Vec::new(),
            extends,
            span: sp(),
        }
    }

    /// Add to `p` a `worker(job : <launched>)` launched from `main`, which also
    /// holds a refcount site on `counted` — the site that puts `counted` in the
    /// universe, so a verdict about it is not vacuous.
    fn launch_a_worker_taking(p: &mut HirProgram, launched: HirType, counted: TypeId) {
        let worker = p.push_function(leaf_fn(0, "worker", vec![param("job", launched)]));
        let call = HirExpr::new(
            HirNodeId::new(0),
            sp(),
            HirType::Unit,
            HirExprKind::Call(HirCallExpr {
                target: HirCallTarget::Function(worker),
                args: vec![],
                callee_span: sp(),
                effect: Default::default(),
            }),
        );
        let spawn = HirExpr::new(
            HirNodeId::new(1),
            sp(),
            HirType::Future(Box::new(HirType::Unit)),
            HirExprKind::Spawn(HirSpawn::task(Box::new(call))),
        );
        let handle = HirType::HeapShared(Box::new(HirType::User(counted)));
        let inc = HirExpr::new(
            HirNodeId::new(2),
            sp(),
            handle.clone(),
            HirExprKind::RefcountInc {
                nullability: Default::default(),
                class_id: Some(counted),
                atomicity: Default::default(),
                inner: Box::new(HirExpr::new(
                    HirNodeId::new(3),
                    sp(),
                    handle,
                    HirExprKind::NullLiteral,
                )),
            },
        );
        p.push_function(HirFunction {
            id: FunctionId::new(1),
            name: "main".into(),
            body: HirBlock::new(
                vec![
                    HirStmt::new(HirStmtKind::Expression(spawn), sp()),
                    HirStmt::new(HirStmtKind::Expression(inc), sp()),
                ],
                sp(),
            ),
            span: sp(),
            ..Default::default()
        });
    }

    fn trait_object(trait_id: TypeId) -> HirType {
        HirType::TraitObject {
            trait_id,
            args: Vec::new(),
        }
    }

    /// The launch sees only the trait. The class behind it holds a
    /// `Shared<Table>`, which both threads then count: `Table` must stay
    /// atomic, though it appears in no type that crosses the launch.
    #[test]
    fn test_thread_locality_shared_held_by_a_declarer_of_a_launched_trait_is_escaping() {
        let mut p = HirProgram::new();
        let table = p.push_type(class_def("Table", vec![]));
        let job = p.push_type(trait_def("Job", Vec::new()));
        p.push_type(class_under(
            "Work",
            None,
            vec![job],
            vec![heap_shared_field("table", table)],
        ));
        launch_a_worker_taking(&mut p, trait_object(job), table);

        run(&mut p);
        assert!(
            !p.thread_local_shared_classes.contains(&table),
            "a declarer of the launched trait holds `Table` through a shared handle"
        );
    }

    /// The same through a trait the launched one extends: the declarer lists
    /// the derived trait and stands behind the base one.
    #[test]
    fn test_thread_locality_shared_held_behind_a_supertrait_is_escaping() {
        let mut p = HirProgram::new();
        let table = p.push_type(class_def("Table", vec![]));
        let job = p.push_type(trait_def("Job", Vec::new()));
        let timed_job = p.push_type(trait_def("TimedJob", vec![job]));
        p.push_type(class_under(
            "Work",
            None,
            vec![timed_job],
            vec![heap_shared_field("table", table)],
        ));
        launch_a_worker_taking(&mut p, trait_object(job), table);

        run(&mut p);
        assert!(!p.thread_local_shared_classes.contains(&table));
    }

    /// A value declared as a class may be an instance of a subclass, whose
    /// fields the declared class does not show.
    #[test]
    fn test_thread_locality_shared_held_by_a_subclass_of_a_launched_class_is_escaping() {
        let mut p = HirProgram::new();
        let table = p.push_type(class_def("Table", vec![]));
        let base = p.push_type(class_def("Base", vec![]));
        p.push_type(class_under(
            "Derived",
            Some(base),
            Vec::new(),
            vec![heap_shared_field("table", table)],
        ));
        let launched = HirType::HeapOwned(Box::new(HirType::User(base)));
        launch_a_worker_taking(&mut p, launched, table);

        run(&mut p);
        assert!(!p.thread_local_shared_classes.contains(&table));
    }

    /// A trait-typed **field** of a launched class reaches its declarers the
    /// same way a trait-typed argument does.
    #[test]
    fn test_thread_locality_shared_held_behind_a_trait_typed_field_is_escaping() {
        let mut p = HirProgram::new();
        let table = p.push_type(class_def("Table", vec![]));
        let job = p.push_type(trait_def("Job", Vec::new()));
        p.push_type(class_under(
            "Work",
            None,
            vec![job],
            vec![heap_shared_field("table", table)],
        ));
        let pool = p.push_type(class_def(
            "Pool",
            vec![HirField {
                name: "job".into(),
                ty: trait_object(job),
                span: sp(),
                visibility: Visibility::Public,
            }],
        ));
        let launched = HirType::HeapOwned(Box::new(HirType::User(pool)));
        launch_a_worker_taking(&mut p, launched, table);

        run(&mut p);
        assert!(!p.thread_local_shared_classes.contains(&table));
    }

    /// The control: a class that declares the launched trait is what brings
    /// `Table` across. One that declares nothing launched leaves it on the
    /// plain count.
    #[test]
    fn test_thread_locality_shared_held_by_an_unrelated_class_stays_thread_local() {
        let mut p = HirProgram::new();
        let table = p.push_type(class_def("Table", vec![]));
        let job = p.push_type(trait_def("Job", Vec::new()));
        p.push_type(class_def(
            "Bystander",
            vec![heap_shared_field("table", table)],
        ));
        launch_a_worker_taking(&mut p, trait_object(job), table);

        run(&mut p);
        assert!(
            p.thread_local_shared_classes.contains(&table),
            "no declarer of the launched trait reaches `Table`"
        );
    }

    /// The refusal says which declared type the class stands behind.
    #[test]
    fn test_thread_locality_refusal_names_the_declared_type_a_declarer_stands_behind() {
        let mut p = HirProgram::new();
        let job = p.push_type(trait_def("Job", Vec::new()));
        let work = p.push_type(class_under("Work", None, vec![job], Vec::new()));
        launch_a_worker_taking(&mut p, trait_object(job), work);

        let recording = axle_sema_decisions::recorder().expect("a fresh thread is not recording");
        run(&mut p);
        let log = recording.take();
        assert!(!p.thread_local_shared_classes.contains(&work));
        assert!(
            log.iter().any(|decision| decision
                .detail
                .contains("declared as `Job` crosses a thread")
                && decision.detail.contains("`Work`")),
            "a refusal names the trait `Work` stands behind"
        );
    }

    // ── fields behind wrappers, inheritance and every launch shape ────────

    /// A public field called `name` of type `ty`.
    fn field_named(name: &str, ty: HirType) -> HirField {
        HirField {
            name: name.into(),
            ty,
            span: sp(),
            visibility: Visibility::Public,
        }
    }

    /// An expression statement that increments the count of a `Shared<counted>`
    /// on the calling thread.
    fn count_stmt(counted: TypeId, id: u32) -> HirStmt {
        let handle = HirType::HeapShared(Box::new(HirType::User(counted)));
        let inc = HirExpr::new(
            HirNodeId::new(id),
            sp(),
            handle.clone(),
            HirExprKind::RefcountInc {
                nullability: Default::default(),
                class_id: Some(counted),
                atomicity: Default::default(),
                inner: Box::new(HirExpr::new(
                    HirNodeId::new(id + 1),
                    sp(),
                    handle,
                    HirExprKind::NullLiteral,
                )),
            },
        );
        HirStmt::new(HirStmtKind::Expression(inc), sp())
    }

    /// Push `main`, which spawns `target` applied to `args` and then counts
    /// `counted` on the calling thread. The count puts `counted` in the universe,
    /// and the spawn is the only escape a verdict on it can read.
    fn spawn_and_count(
        p: &mut HirProgram,
        target: HirCallTarget,
        args: Vec<HirExpr>,
        counted: TypeId,
    ) {
        let call = HirExpr::new(
            HirNodeId::new(30),
            sp(),
            HirType::Unit,
            HirExprKind::Call(HirCallExpr {
                target,
                args,
                callee_span: sp(),
                effect: Default::default(),
            }),
        );
        let spawn = HirExpr::new(
            HirNodeId::new(31),
            sp(),
            HirType::Future(Box::new(HirType::Unit)),
            HirExprKind::Spawn(HirSpawn::task(Box::new(call))),
        );
        p.push_function(HirFunction {
            name: "main".into(),
            body: HirBlock::new(
                vec![
                    HirStmt::new(HirStmtKind::Expression(spawn), sp()),
                    count_stmt(counted, 32),
                ],
                sp(),
            ),
            span: sp(),
            ..Default::default()
        });
    }

    /// Push `main`, which counts `counted` and spawns nothing.
    fn count_only_main(p: &mut HirProgram, counted: TypeId) {
        p.push_function(HirFunction {
            name: "main".into(),
            body: HirBlock::new(vec![count_stmt(counted, 70)], sp()),
            span: sp(),
            ..Default::default()
        });
    }

    /// A `FreeArray` statement whose slots are released by `RefcountDec` on
    /// `class` at `atomicity`.
    fn free_array_stmt(
        class: TypeId,
        atomicity: axle_hir_core::verdict::RefcountAtomicity,
    ) -> HirStmt {
        HirStmt::new(
            HirStmtKind::FreeArray {
                ptr: HirExpr::new(
                    HirNodeId::new(80),
                    sp(),
                    HirType::Unit,
                    HirExprKind::NullLiteral,
                ),
                element_cleanup: axle_hir_core::verdict::ArrayElementCleanup::RefcountDec(
                    Some(class),
                    atomicity,
                ),
            },
            sp(),
        )
    }

    /// The `ReclaimSlot` form of `free_array_stmt`: one overwritten slot.
    fn reclaim_slot_stmt(
        class: TypeId,
        atomicity: axle_hir_core::verdict::RefcountAtomicity,
    ) -> HirStmt {
        HirStmt::new(
            HirStmtKind::ReclaimSlot {
                place: HirExpr::new(
                    HirNodeId::new(81),
                    sp(),
                    HirType::Unit,
                    HirExprKind::NullLiteral,
                ),
                cleanup: axle_hir_core::verdict::ArrayElementCleanup::RefcountDec(
                    Some(class),
                    atomicity,
                ),
            },
            sp(),
        )
    }

    /// `Shared<Table>` held in an enum payload of a launched enum: the payload
    /// is a field of the enum, so the field graph must reach it.
    #[test]
    fn test_thread_locality_shared_in_an_enum_payload_of_a_launched_type_is_escaping() {
        let mut p = HirProgram::new();
        let table = p.push_type(class_def("Table", vec![]));
        let slot = p.push_type(HirTypeDef::Enum {
            name: "Slot".into(),
            backing: HirType::I32,
            variants: vec![axle_hir::program::HirEnumVariant {
                name: "Held".into(),
                fields: vec![HirType::HeapShared(Box::new(HirType::User(table)))],
                discriminant: 0,
                span: sp(),
            }],
            traits: Vec::new(),
            methods: Vec::new(),
            span: sp(),
        });
        launch_a_worker_taking(&mut p, HirType::User(slot), table);

        run(&mut p);
        assert!(
            !p.thread_local_shared_classes.contains(&table),
            "a payload of a launched enum holds `Table` through a shared handle"
        );
    }

    /// A struct is a value type with its own field list; a launched struct's
    /// `Shared` field is reachable like a class field.
    #[test]
    fn test_thread_locality_shared_in_a_struct_field_of_a_launched_type_is_escaping() {
        let mut p = HirProgram::new();
        let table = p.push_type(class_def("Table", vec![]));
        let pair = p.push_type(HirTypeDef::Struct {
            name: "Pair".into(),
            fields: vec![heap_shared_field("table", table)],
            traits: Vec::new(),
            methods: Vec::new(),
            type_params: Vec::new(),
            type_args: Vec::new(),
            template_id: None,
            span: sp(),
        });
        launch_a_worker_taking(&mut p, HirType::User(pair), table);

        run(&mut p);
        assert!(!p.thread_local_shared_classes.contains(&table));
    }

    /// A `Shared<Table>` inside a tuple field: the tuple is a composite carrier
    /// and its element is a co-owned handle.
    #[test]
    fn test_thread_locality_shared_in_a_tuple_field_of_a_launched_class_is_escaping() {
        let mut p = HirProgram::new();
        let table = p.push_type(class_def("Table", vec![]));
        let work = p.push_type(class_def(
            "Work",
            vec![field_named(
                "pair",
                HirType::Tuple(
                    vec![
                        HirType::HeapShared(Box::new(HirType::User(table))),
                        HirType::I32,
                    ]
                    .into(),
                ),
            )],
        ));
        launch_a_worker_taking(&mut p, HirType::User(work), table);

        run(&mut p);
        assert!(!p.thread_local_shared_classes.contains(&table));
    }

    /// A `Shared<Table>` inside a `Future` field: the future's result co-owns
    /// the block it carries.
    #[test]
    fn test_thread_locality_shared_in_a_future_field_of_a_launched_class_is_escaping() {
        let mut p = HirProgram::new();
        let table = p.push_type(class_def("Table", vec![]));
        let work = p.push_type(class_def(
            "Work",
            vec![field_named(
                "pending",
                HirType::Future(Box::new(HirType::HeapShared(Box::new(HirType::User(
                    table,
                ))))),
            )],
        ));
        launch_a_worker_taking(&mut p, HirType::User(work), table);

        run(&mut p);
        assert!(!p.thread_local_shared_classes.contains(&table));
    }

    /// A nullable `Shared<Table>` field: the nullable wrapper must be peeled to
    /// reach the handle.
    #[test]
    fn test_thread_locality_shared_in_a_nullable_field_of_a_launched_class_is_escaping() {
        let mut p = HirProgram::new();
        let table = p.push_type(class_def("Table", vec![]));
        let work = p.push_type(class_def(
            "Work",
            vec![field_named(
                "maybe",
                HirType::Nullable(Box::new(HirType::HeapShared(Box::new(HirType::User(
                    table,
                ))))),
            )],
        ));
        launch_a_worker_taking(&mut p, HirType::User(work), table);

        run(&mut p);
        assert!(!p.thread_local_shared_classes.contains(&table));
    }

    /// A `Shared<Table>[]` field: one array level is peeled, and every slot
    /// owns a shared block.
    #[test]
    fn test_thread_locality_shared_in_an_array_field_of_a_launched_class_is_escaping() {
        let mut p = HirProgram::new();
        let table = p.push_type(class_def("Table", vec![]));
        let work = p.push_type(class_def(
            "Work",
            vec![field_named(
                "slots",
                HirType::Array {
                    elem: Box::new(HirType::HeapShared(Box::new(HirType::User(table)))),
                    size: ArraySize::Dynamic,
                },
            )],
        ));
        launch_a_worker_taking(&mut p, HirType::User(work), table);

        run(&mut p);
        assert!(!p.thread_local_shared_classes.contains(&table));
    }

    /// `Table` sits behind an *owned* field of the launched class: the owned
    /// edge carries the field-graph walk on to `Child`, whose shared field
    /// reaches `Table`.
    #[test]
    fn test_thread_locality_shared_reached_through_an_owned_field_is_escaping() {
        let mut p = HirProgram::new();
        let table = p.push_type(class_def("Table", vec![]));
        let child = p.push_type(class_def("Child", vec![heap_shared_field("table", table)]));
        let work = p.push_type(class_def(
            "Work",
            vec![field_named(
                "child",
                HirType::HeapOwned(Box::new(HirType::User(child))),
            )],
        ));
        launch_a_worker_taking(&mut p, HirType::User(work), table);

        run(&mut p);
        assert!(!p.thread_local_shared_classes.contains(&table));
    }

    /// The launched class declares no field itself: its base holds the
    /// `Shared<Table>`, and an inherited field is part of the launched class.
    #[test]
    fn test_thread_locality_shared_inherited_from_a_base_of_a_launched_class_is_escaping() {
        let mut p = HirProgram::new();
        let table = p.push_type(class_def("Table", vec![]));
        let base = p.push_type(class_def("Base", vec![heap_shared_field("table", table)]));
        let derived = p.push_type(class_under("Derived", Some(base), Vec::new(), Vec::new()));
        launch_a_worker_taking(&mut p, HirType::User(derived), table);

        run(&mut p);
        assert!(!p.thread_local_shared_classes.contains(&table));
    }

    /// A spawn through a trait method runs the declarer's body, so the
    /// body's parameters escape. The launch names only the trait.
    #[test]
    fn test_thread_locality_trait_method_spawn_seeds_the_declarer_signature() {
        let mut p = HirProgram::new();
        let table = p.push_type(class_def("Table", vec![]));
        let job = p.push_type(trait_def("Job", Vec::new()));
        let work = p.push_type(class_under("Work", None, vec![job], Vec::new()));
        let run_body = p.push_function(leaf_fn(
            0,
            "run",
            vec![param(
                "table",
                HirType::HeapShared(Box::new(HirType::User(table))),
            )],
        ));
        p.trait_dispatch_rows.insert((job, work), vec![run_body]);
        spawn_and_count(
            &mut p,
            HirCallTarget::TraitMethod {
                trait_id: job,
                method_index: TraitMethodIndex::new(0),
            },
            Vec::new(),
            table,
        );

        run(&mut p);
        assert!(
            !p.thread_local_shared_classes.contains(&table),
            "the declarer's parameter is a `Shared<Table>` on another thread"
        );
    }

    /// A body-less `extern "C"` function may hand its return value to a thread
    /// this program cannot see, so its return type escapes like a parameter.
    #[test]
    fn test_thread_locality_native_return_type_class_is_escaping() {
        let mut p = HirProgram::new();
        let table = p.push_type(class_def("Table", vec![]));
        let mut source = leaf_fn(0, "native_source", Vec::new());
        source.is_native = true;
        source.return_type = HirType::HeapShared(Box::new(HirType::User(table)));
        p.push_function(source);
        count_only_main(&mut p, table);

        run(&mut p);
        assert!(!p.thread_local_shared_classes.contains(&table));
    }

    /// The return type of a launched function reaches the spawning thread's
    /// result, so it escapes with the launch.
    #[test]
    fn test_thread_locality_launched_return_type_class_is_escaping() {
        let mut p = HirProgram::new();
        let table = p.push_type(class_def("Table", vec![]));
        let mut factory = leaf_fn(0, "factory", Vec::new());
        factory.return_type = HirType::HeapShared(Box::new(HirType::User(table)));
        let factory_id = p.push_function(factory);
        spawn_and_count(
            &mut p,
            HirCallTarget::Function(factory_id),
            Vec::new(),
            table,
        );

        run(&mut p);
        assert!(!p.thread_local_shared_classes.contains(&table));
    }

    /// A launched method runs on the other thread with its receiver's class in
    /// hand, so that class and everything it holds escape.
    #[test]
    fn test_thread_locality_method_launch_seeds_its_owning_class() {
        let mut p = HirProgram::new();
        let table = p.push_type(class_def("Table", vec![]));
        let work = p.push_type(class_def("Work", vec![heap_shared_field("table", table)]));
        let mut method = leaf_fn(0, "run", Vec::new());
        method.kind = HirFunctionKind::Method {
            class: work,
            self_param: ParamId::new(0),
        };
        let method_id = p.push_function(method);
        spawn_and_count(
            &mut p,
            HirCallTarget::Function(method_id),
            Vec::new(),
            table,
        );

        run(&mut p);
        assert!(!p.thread_local_shared_classes.contains(&table));
    }

    /// A spawn's argument is seeded from its own static type, not from the
    /// callee's parameter list: a tuple argument carrying a `Shared<Table>`
    /// escapes even though the callee takes no parameter.
    #[test]
    fn test_thread_locality_spawn_tuple_argument_class_is_escaping() {
        let mut p = HirProgram::new();
        let table = p.push_type(class_def("Table", vec![]));
        let worker = p.push_function(leaf_fn(0, "worker", Vec::new()));
        let pair_ty = HirType::Tuple(
            vec![
                HirType::HeapShared(Box::new(HirType::User(table))),
                HirType::I32,
            ]
            .into(),
        );
        let arg = HirExpr::new(HirNodeId::new(20), sp(), pair_ty, HirExprKind::NullLiteral);
        spawn_and_count(&mut p, HirCallTarget::Function(worker), vec![arg], table);

        run(&mut p);
        assert!(!p.thread_local_shared_classes.contains(&table));
    }

    /// A class named only by a `FreeArray` slot cleanup is a refcount site codegen
    /// looks up, so it is in the universe and can be promoted.
    #[test]
    fn test_thread_locality_class_named_only_by_a_free_array_slot_is_in_the_universe() {
        let mut p = HirProgram::new();
        let table = p.push_type(class_def("Table", vec![]));
        p.push_function(HirFunction {
            name: "main".into(),
            body: HirBlock::new(
                vec![free_array_stmt(
                    table,
                    axle_hir_core::verdict::RefcountAtomicity::Atomic,
                )],
                sp(),
            ),
            span: sp(),
            ..Default::default()
        });

        run(&mut p);
        assert!(
            p.thread_local_shared_classes.contains(&table),
            "a slot cleanup of a never-spawned class is a refcount site"
        );
    }

    /// The `FreeArray` slot cleanup of a thread-local class is stamped plain. The
    /// default is `Atomic`, so a stamper that skips the statement leaves the
    /// default in place and fails this test.
    #[test]
    fn test_thread_locality_free_array_slot_of_a_thread_local_class_is_plain() {
        let mut p = HirProgram::new();
        let table = p.push_type(class_def("Table", vec![]));
        p.push_function(HirFunction {
            name: "main".into(),
            body: HirBlock::new(
                vec![free_array_stmt(
                    table,
                    axle_hir_core::verdict::RefcountAtomicity::Atomic,
                )],
                sp(),
            ),
            span: sp(),
            ..Default::default()
        });

        run(&mut p);
        let HirStmtKind::FreeArray {
            element_cleanup, ..
        } = &p.functions[0].body.stmts[0].kind
        else {
            panic!("expected a FreeArray statement");
        };
        let axle_hir_core::verdict::ArrayElementCleanup::RefcountDec(_, atomicity) =
            element_cleanup
        else {
            panic!("expected a RefcountDec slot cleanup");
        };
        assert_eq!(*atomicity, axle_hir_core::verdict::RefcountAtomicity::Plain);
    }

    /// The same statement over a class that escapes keeps `Atomic`. It is seeded
    /// `Plain`, so the assertion proves the stamper rewrote the slot rather than
    /// leaving the seed in place.
    #[test]
    fn test_thread_locality_free_array_slot_of_an_escaping_class_is_atomic() {
        let mut p = HirProgram::new();
        let table = p.push_type(class_def("Table", vec![]));
        launch_a_worker_taking(
            &mut p,
            HirType::HeapShared(Box::new(HirType::User(table))),
            table,
        );
        p.functions[1].body.stmts.push(free_array_stmt(
            table,
            axle_hir_core::verdict::RefcountAtomicity::Plain,
        ));

        run(&mut p);
        let HirStmtKind::FreeArray {
            element_cleanup, ..
        } = &p.functions[1].body.stmts[2].kind
        else {
            panic!("expected a FreeArray statement");
        };
        let axle_hir_core::verdict::ArrayElementCleanup::RefcountDec(_, atomicity) =
            element_cleanup
        else {
            panic!("expected a RefcountDec slot cleanup");
        };
        assert_eq!(
            *atomicity,
            axle_hir_core::verdict::RefcountAtomicity::Atomic
        );
    }

    /// The `ReclaimSlot` statement is stamped by the same walk as `FreeArray`:
    /// a thread-local class's overwritten slot is plain.
    #[test]
    fn test_thread_locality_reclaim_slot_of_a_thread_local_class_is_plain() {
        let mut p = HirProgram::new();
        let table = p.push_type(class_def("Table", vec![]));
        p.push_function(HirFunction {
            name: "main".into(),
            body: HirBlock::new(
                vec![reclaim_slot_stmt(
                    table,
                    axle_hir_core::verdict::RefcountAtomicity::Atomic,
                )],
                sp(),
            ),
            span: sp(),
            ..Default::default()
        });

        run(&mut p);
        let HirStmtKind::ReclaimSlot { cleanup, .. } = &p.functions[0].body.stmts[0].kind else {
            panic!("expected a ReclaimSlot statement");
        };
        let axle_hir_core::verdict::ArrayElementCleanup::RefcountDec(_, atomicity) = cleanup else {
            panic!("expected a RefcountDec slot cleanup");
        };
        assert_eq!(*atomicity, axle_hir_core::verdict::RefcountAtomicity::Plain);
    }

    /// A borrowed launched parameter carries its class like an owned one: the
    /// borrow is a view of the same object on the other thread.
    #[test]
    fn test_thread_locality_shared_held_by_a_borrowed_launched_param_is_escaping() {
        let mut p = HirProgram::new();
        let table = p.push_type(class_def("Table", vec![]));
        let work = p.push_type(class_def("Work", vec![heap_shared_field("table", table)]));
        launch_a_worker_taking(
            &mut p,
            HirType::Borrow(Box::new(HirType::User(work))),
            table,
        );

        run(&mut p);
        assert!(!p.thread_local_shared_classes.contains(&table));
    }

    /// A weak handle co-owns its block, so a `Weak<Table>` field of a launched
    /// class escapes like a shared one.
    #[test]
    fn test_thread_locality_weak_field_of_a_launched_class_is_escaping() {
        let mut p = HirProgram::new();
        let table = p.push_type(class_def("Table", vec![]));
        let work = p.push_type(class_def(
            "Work",
            vec![field_named(
                "parent",
                HirType::HeapWeak(Box::new(HirType::User(table))),
            )],
        ));
        launch_a_worker_taking(&mut p, HirType::User(work), table);

        run(&mut p);
        assert!(!p.thread_local_shared_classes.contains(&table));
    }

    /// A spawned constructor runs with its parameters on the new thread. The
    /// allocation names the constructor the site resolved, and the parameter's
    /// `Shared<Table>` escapes through it.
    #[test]
    fn test_thread_locality_spawned_constructor_parameter_class_is_escaping() {
        let mut p = HirProgram::new();
        let table = p.push_type(class_def("Table", vec![]));
        let work = p.push_type(class_def("Work", vec![]));
        let mut ctor = leaf_fn(
            0,
            "Work__ctor",
            vec![param(
                "table",
                HirType::HeapShared(Box::new(HirType::User(table))),
            )],
        );
        ctor.kind = HirFunctionKind::Constructor {
            class: work,
            self_param: ParamId::new(0),
        };
        let ctor_id = p.push_function(ctor);
        let alloc = HirExpr::new(
            HirNodeId::new(50),
            sp(),
            HirType::User(work),
            HirExprKind::HeapAlloc(axle_hir::expr::HirAllocation {
                escape: Default::default(),
                ctor: Default::default(),
                ctor_fid: Some(ctor_id),
                ty: work,
                args: Vec::new(),
                strategy: Default::default(),
                unwind: Default::default(),
            }),
        );
        let spawn = HirExpr::new(
            HirNodeId::new(51),
            sp(),
            HirType::Future(Box::new(HirType::Unit)),
            HirExprKind::Spawn(HirSpawn::task(Box::new(alloc))),
        );
        p.push_function(HirFunction {
            name: "main".into(),
            body: HirBlock::new(
                vec![
                    HirStmt::new(HirStmtKind::Expression(spawn), sp()),
                    count_stmt(table, 60),
                ],
                sp(),
            ),
            span: sp(),
            ..Default::default()
        });

        run(&mut p);
        assert!(!p.thread_local_shared_classes.contains(&table));
    }

    /// A launched parameter that is an array of `Shared<Table>` escapes its
    /// element class.
    #[test]
    fn test_thread_locality_array_launched_param_class_is_escaping() {
        let mut p = HirProgram::new();
        let table = p.push_type(class_def("Table", vec![]));
        launch_a_worker_taking(
            &mut p,
            HirType::Array {
                elem: Box::new(HirType::HeapShared(Box::new(HirType::User(table)))),
                size: ArraySize::Dynamic,
            },
            table,
        );

        run(&mut p);
        assert!(!p.thread_local_shared_classes.contains(&table));
    }

    /// An exception class is a class with fields of its own: a `Shared<Table>`
    /// field of a launched exception escapes.
    #[test]
    fn test_thread_locality_exception_field_of_a_launched_type_is_escaping() {
        let mut p = HirProgram::new();
        let table = p.push_type(class_def("Table", vec![]));
        let boom = p.push_type(HirTypeDef::Exception {
            name: "Boom".into(),
            base: None,
            traits: Vec::new(),
            fields: vec![heap_shared_field("table", table)],
            methods: Vec::new(),
            span: sp(),
        });
        launch_a_worker_taking(&mut p, HirType::User(boom), table);

        run(&mut p);
        assert!(!p.thread_local_shared_classes.contains(&table));
    }

    /// A launched nullable parameter reaches its `Shared<Table>` through the
    /// wrapper.
    #[test]
    fn test_thread_locality_nullable_launched_param_class_is_escaping() {
        let mut p = HirProgram::new();
        let table = p.push_type(class_def("Table", vec![]));
        launch_a_worker_taking(
            &mut p,
            HirType::Nullable(Box::new(HirType::HeapShared(Box::new(HirType::User(
                table,
            ))))),
            table,
        );

        run(&mut p);
        assert!(!p.thread_local_shared_classes.contains(&table));
    }

    /// A launched base class whose instance is a grandchild: the declared type
    /// may stand for any descendant, so the grandchild's `Shared<Table>` escapes
    /// even though neither the base nor the middle class holds it.
    #[test]
    fn test_thread_locality_grandchild_instance_of_a_launched_base_is_escaping() {
        let mut p = HirProgram::new();
        let table = p.push_type(class_def("Table", vec![]));
        let base = p.push_type(class_def("Base", vec![]));
        let mid = p.push_type(class_under("Mid", Some(base), Vec::new(), Vec::new()));
        p.push_type(class_under(
            "Leaf",
            Some(mid),
            Vec::new(),
            vec![heap_shared_field("table", table)],
        ));
        launch_a_worker_taking(&mut p, HirType::User(base), table);

        run(&mut p);
        assert!(!p.thread_local_shared_classes.contains(&table));
    }
}

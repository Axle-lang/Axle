//! Thread-locality analysis — which `Shared<T>` classes are **proven** to
//! never cross a `spawn` boundary, and can therefore drop the atomic
//! strong-count traffic (`atomicrmw` + drop-edge `fence`) in favour of a
//! plain load/add/sub/store.
//!
//! Entry: a whole [`HirProgram`] with `trait_dispatch_rows` filled (the analysis
//! reads it to resolve a `spawn`-through-a-trait-typed-receiver dispatch to
//! every concrete override). Exit — the per-class fact reaches codegen two
//! ways, both derived from the same `thread_local` set so they can never
//! disagree:
//!
//! * every [`axle_hir::HirExprKind::RefcountInc`] / `RefcountDec` node and
//!   every [`axle_hir::ArrayElementCleanup::RefcountDec`] slot cleanup gets
//!   its `atomicity` field **stamped in place** ([`stamp::stamp_atomicity`])
//!   — the CONV-001 idiom (like `idx_signedness`): codegen's hot refcount
//!   emitters read the field off the node, no table lookup, no `class_id`
//!   threaded into the emitter;
//! * [`HirProgram::thread_local_shared_classes`] keeps the raw per-class
//!   set for the handful of codegen sites with **no** HIR refcount node to
//!   stamp — a bare-pointer inc/dec on a value already in hand (a closure
//!   capture, an env-drop, `Shared::try_unwrap`) — which resolve atomicity
//!   from the value's class at that (non-hot-path) call site instead.
//!
//! Per-**class**, not per-allocation: two aliases of the same class share
//! the same stamp, so aliasing / reassignment can never inc atomically at
//! one site and non-atomically at another.
//!
//! # Algorithm
//!
//! 1. **Seed `escaping`** ([`seed`]) from every `Spawn` site: the spawned
//!    argument's own static class, plus every param / return / receiver
//!    class of the spawn's resolved target(s) — a direct call, a
//!    virtual/trait dispatch (every concrete override in `trait_dispatch_rows`),
//!    or a `new Class(args)` allocation (its constructor).
//! 2. **Seed `escaping`** from every body-less `extern "C"` function's params /
//!    return — the FFI boundary is a thread channel this analysis cannot
//!    see through, so it is conservatively treated the same as a spawn
//!    target.
//! 3. **Close** `escaping` over the class-field graph: starting from every
//!    seeded class, walk its fields (including inherited ones) and enum
//!    variant payloads. Every class nested in a field
//!    ([`collect_nested_class_ids`] — through the pointer / array wrappers
//!    **and** the `Tuple` / `Task` / `Future` composite carriers) is pushed
//!    onto the worklist so its own fields are explored in turn; every class
//!    sitting under a `Shared` / `Weak` layer in the field
//!    ([`collect_shared_weak_class_ids`], the same composite-aware descent)
//!    additionally marks that class as escaping — the shared block is
//!    reachable from an already-escaping object graph. Descending the
//!    composites is load-bearing: a `Shared<D>` hidden in a `(Shared<D>,
//!    i32)` tuple field or a `Future<Shared<D>>` is otherwise dropped by a
//!    single-class peel, promoting `D` to a non-atomic count it shares
//!    across threads (a torn count → double free).
//! 4. **Bound the output** ([`stamp::collect_universe`]) to the `universe`
//!    of classes that actually appear at a refcount site anywhere in the
//!    program (a `RefcountInc` / `RefcountDec` / `SharedAlloc` node, an
//!    `ArrayElementCleanup::RefcountDec` slot cleanup, or a `Shared` /
//!    `Weak` field type) — a class outside this set is never looked up by
//!    codegen, so including or excluding it is a no-op; bounding to it
//!    just keeps the stamped set small.
//!
//! `thread_local = universe \ escaping`.
//!
//! Conservative by construction: the seeds and the field-graph closure only
//! ever *add* to `escaping`, never remove from it, so a class this pass
//! cannot fully account for stays on the safe (atomic) path. An empty
//! output (an un-run pass, or a program with no `Shared<T>` at all) is
//! always correct — every class keeps the atomic path, exactly today's
//! behaviour.

mod seed;
mod stamp;

use std::collections::HashSet;

use axle_hir::{HirField, HirProgram, HirType, HirTypeDef, TypeId};
use axle_hir_facts::ownership::retention::OwnershipFacts;

/// Compute the per-class thread-local set, stamp it onto every refcount
/// node ([`stamp::stamp_atomicity`]), and store the raw set on
/// [`HirProgram::thread_local_shared_classes`] for the few node-less
/// call sites. Idempotent: recomputed from scratch each run.
pub(crate) fn run(program: &mut HirProgram) {
    let ownership = OwnershipFacts::build(program);

    let mut escaping: HashSet<TypeId> = HashSet::new();
    let mut reachable: HashSet<TypeId> = HashSet::new();
    let mut worklist: Vec<TypeId> = Vec::new();

    seed::seed_spawn_sites(
        program,
        &ownership,
        &mut escaping,
        &mut reachable,
        &mut worklist,
    );
    seed::seed_native_functions(program, &mut escaping, &mut reachable, &mut worklist);
    seed::close_over_field_graph(program, &mut escaping, &mut reachable, &mut worklist);

    let universe = stamp::collect_universe(program);
    let thread_local: HashSet<TypeId> = universe.difference(&escaping).copied().collect();

    stamp::stamp_atomicity(program, &thread_local);
    program.thread_local_shared_classes = thread_local;
}

/// Every field type declared directly on `def` — struct/class/exception
/// fields, or the flattened payload types of every enum variant. Empty for
/// a trait or alias (neither carries a field/payload shape). Shared by
/// [`seed::close_over_field_graph`] (walks only reachable classes) and
/// [`stamp::collect_universe`] (walks every class unconditionally).
pub(super) fn type_field_types(def: &HirTypeDef) -> Vec<&HirType> {
    match def {
        HirTypeDef::Struct { fields, .. }
        | HirTypeDef::Class { fields, .. }
        | HirTypeDef::Exception { fields, .. } => fields.iter().map(|f: &HirField| &f.ty).collect(),
        HirTypeDef::Enum { variants, .. } => {
            variants.iter().flat_map(|v| v.fields.iter()).collect()
        }
        HirTypeDef::Trait { .. } | HirTypeDef::Alias { .. } => Vec::new(),
    }
}

/// Collect into `out` every terminal class id nested anywhere in `ty` — the
/// successor / seed relation the thread-locality taint follows. Descends the
/// pointer / nullable / arena wrappers, one or more `Array` levels, **and**
/// the composite value carriers that genuinely hold instances: `Tuple`
/// elements and a concurrency handle's result (`Task<T>` / `Future<T>`).
///
/// This is the multi-class generalisation of `peel_class_id_through_array`,
/// which yields at most one class and stops at a composite: a `Shared<D>`
/// smuggled inside a `(Shared<D>, i32)` tuple field, or a `Future<Shared<D>>`,
/// is a real reachability edge that the single-peel form silently drops —
/// leaving `D` wrongly promotable to the non-atomic refcount path even though
/// it escapes through the composite (a torn cross-thread count → double-free).
///
/// A `Function` value is deliberately **not** descended: a stored fn / closure
/// holds no instance per signature type, and a captured `Shared<D>` lives in
/// the closure's separate env class, reached through the ordinary field graph.
/// `Range` / raw `Ptr` / `Vec` / scalars own no class instance either.
pub(super) fn collect_nested_class_ids(ty: &HirType, out: &mut Vec<TypeId>) {
    match ty {
        HirType::User(id) => out.push(*id),
        HirType::HeapOwned(inner)
        | HirType::HeapShared(inner)
        | HirType::HeapWeak(inner)
        | HirType::Borrow(inner)
        | HirType::Nullable(inner)
        | HirType::Task(inner)
        | HirType::Future(inner) => collect_nested_class_ids(inner, out),
        HirType::ArenaRef(inner, _) => collect_nested_class_ids(inner, out),
        HirType::Array { elem, .. } => collect_nested_class_ids(elem, out),
        HirType::Tuple(elems) => {
            for e in elems {
                collect_nested_class_ids(e, out);
            }
        }
        HirType::Function(_)
        | HirType::Range(_)
        | HirType::Ptr(_)
        | HirType::Vec { .. }
        | HirType::I8
        | HirType::I16
        | HirType::I32
        | HirType::I64
        | HirType::U8
        | HirType::U16
        | HirType::U32
        | HirType::U64
        | HirType::F32
        | HirType::F64
        | HirType::Bool
        | HirType::Char
        | HirType::Unit
        | HirType::Error
        | HirType::String
        | HirType::TypeParam(_) => {}
    }
}

/// Collect into `out` every class id that sits **under a `HeapShared` /
/// `HeapWeak` layer** anywhere in `ty` — the classes whose shared block is
/// co-owned along `ty` and must therefore stay on the atomic refcount path
/// when `ty` escapes. Descends the same wrapper / array / `Tuple` /
/// `Task` / `Future` carriers as [`collect_nested_class_ids`], so a
/// `(Shared<D>, i32)` tuple field or a `Future<Shared<D>>` still taints `D`.
///
/// The critical soundness edge: an under-collection here (a `Shared<D>`
/// missed because it hid in a composite) promotes `D` to a non-atomic
/// inc/dec while it is in fact shared across a `spawn` boundary — a torn
/// strong count → double free. Over-collection only forgoes the thread-local
/// optimisation, so descending liberally is the safe direction.
pub(super) fn collect_shared_weak_class_ids(ty: &HirType, out: &mut Vec<TypeId>) {
    match ty {
        HirType::HeapShared(inner) | HirType::HeapWeak(inner) => {
            // Every class reachable under the shared/weak layer co-owns the
            // block; then keep descending for a deeper `Shared<Shared<D>>` /
            // `Shared<(Weak<E>,)>` nesting.
            collect_nested_class_ids(inner, out);
            collect_shared_weak_class_ids(inner, out);
        }
        HirType::HeapOwned(inner)
        | HirType::Borrow(inner)
        | HirType::Nullable(inner)
        | HirType::Task(inner)
        | HirType::Future(inner) => collect_shared_weak_class_ids(inner, out),
        HirType::ArenaRef(inner, _) => collect_shared_weak_class_ids(inner, out),
        HirType::Array { elem, .. } => collect_shared_weak_class_ids(elem, out),
        HirType::Tuple(elems) => {
            for e in elems {
                collect_shared_weak_class_ids(e, out);
            }
        }
        HirType::User(_)
        | HirType::Function(_)
        | HirType::Range(_)
        | HirType::Ptr(_)
        | HirType::Vec { .. }
        | HirType::I8
        | HirType::I16
        | HirType::I32
        | HirType::I64
        | HirType::U8
        | HirType::U16
        | HirType::U32
        | HirType::U64
        | HirType::F32
        | HirType::F64
        | HirType::Bool
        | HirType::Char
        | HirType::Unit
        | HirType::Error
        | HirType::String
        | HirType::TypeParam(_) => {}
    }
}

#[cfg(test)]
mod tests {
    use axle_common::OwnershipKind;
    use axle_hir::ArraySize;
    use axle_hir::FnAbi;
    use axle_hir::FunctionId;

    use super::*;
    use axle_diagnostics::Span;
    use axle_hir::{
        HirBlock, HirCallExpr, HirCallTarget, HirExpr, HirExprKind, HirFunction, HirFunctionKind,
        HirNodeId, HirParameter, HirStmt, HirStmtKind, ParamId, Visibility,
    };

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
            slot_class: Default::default(),
            abi_attrs: Default::default(),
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
            HirType::Task(Box::new(HirType::Unit)),
            HirExprKind::Spawn(Box::new(call)),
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
            HirType::Task(Box::new(HirType::Unit)),
            HirExprKind::Spawn(Box::new(call)),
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

    /// B2 regression — a `Shared<D>` nested in a `Tuple` field must be seen by
    /// BOTH collectors. The single-class peel returned `None` for a tuple, so
    /// `D` was dropped from the escape closure and wrongly promoted to a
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
    fn test_collect_shared_weak_through_future_finds_class() {
        let ty = HirType::Future(Box::new(HirType::HeapShared(Box::new(user(5)))));
        assert_eq!(shared_ids(&ty), vec![TypeId::new(5)]);
    }

    /// `Task<own Shared<D>>` — the composite-then-wrapper nesting must peel
    /// fully to `D`.
    #[test]
    fn test_collect_shared_weak_through_task_owned_shared_finds_class() {
        let ty = HirType::Task(Box::new(HirType::HeapOwned(Box::new(HirType::HeapShared(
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
        let sig = axle_hir::FunctionSig {
            params: vec![HirType::HeapShared(Box::new(user(4)))],
            return_type: Box::new(HirType::Unit),
            is_async: false,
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
                axle_hir::HirEnumVariant {
                    name: "A".into(),
                    fields: vec![HirType::HeapShared(Box::new(user(0)))],
                    discriminant: 0,
                    span: sp(),
                },
                axle_hir::HirEnumVariant {
                    name: "B".into(),
                    fields: vec![HirType::I32],
                    discriminant: 1,
                    span: sp(),
                },
            ],
            implements: vec![],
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
}

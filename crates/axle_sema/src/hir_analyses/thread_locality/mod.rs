//! Thread-locality analysis — which `Shared<T>` classes are **proven** to
//! never cross a `spawn` boundary, and can therefore drop the atomic
//! strong-count traffic (`atomicrmw` + drop-edge `fence`) in favour of a
//! plain load/add/sub/store.
//!
//! Entry: a whole [`HirProgram`] with `trait_vtables` filled (the analysis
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
//!    virtual/trait dispatch (every concrete override in `trait_vtables`),
//!    or a `new Class(args)` allocation (its constructor).
//! 2. **Seed `escaping`** from every `native`-bodied function's params /
//!    return — the FFI boundary is a thread channel this analysis cannot
//!    see through, so it is conservatively treated the same as a spawn
//!    target.
//! 3. **Close** `escaping` over the class-field graph: starting from every
//!    seeded class, walk its fields (including inherited ones) and enum
//!    variant payloads. A field that is (or is an array of) a class is
//!    pushed onto the worklist so its own fields are explored in turn; a
//!    field that is specifically `Shared<D>` / `Weak<D>` additionally marks
//!    `D` itself as escaping (the shared block is reachable from an
//!    already-escaping object graph).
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

use crate::hir_shared::ownership_facts::OwnershipFacts;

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

/// Peel through every memory / value wrapper (`HeapOwned` / `HeapShared` /
/// `HeapWeak` / `Borrow` / `ArenaRef` / `Nullable` / array-of-class) down to
/// the class `TypeId` underneath, if any. Extends
/// [`HirType::peel_class_id`] with the array case — a field declared `T[]`
/// (or a wrapped buffer of it) still names a class through its element.
pub(super) fn peel_deep_class_id(ty: &HirType) -> Option<TypeId> {
    match ty {
        HirType::User(id) => Some(*id),
        HirType::HeapOwned(inner)
        | HirType::HeapShared(inner)
        | HirType::HeapWeak(inner)
        | HirType::Borrow(inner)
        | HirType::Nullable(inner) => peel_deep_class_id(inner),
        HirType::ArenaRef(inner, _) => peel_deep_class_id(inner),
        HirType::Array { elem, .. } => peel_deep_class_id(elem),
        HirType::I8
        | HirType::I16
        | HirType::I32
        | HirType::I64
        | HirType::F32
        | HirType::F64
        | HirType::Bool
        | HirType::Char
        | HirType::Unit
        | HirType::Error
        | HirType::String
        | HirType::Tuple(_)
        | HirType::Function(_)
        | HirType::Task(_)
        | HirType::Future(_)
        | HirType::Range(_)
        | HirType::Vec { .. }
        | HirType::Ptr(_)
        | HirType::TypeParam(_) => None,
    }
}

/// `true` when peeling `ty`'s wrapper chain (`HeapOwned` / `Borrow` /
/// `ArenaRef` / `Nullable` / array-of-class) reaches a `HeapShared` or
/// `HeapWeak` layer before the terminal class — i.e. `ty` is (or holds,
/// through one array level) a `Shared<D>` / `Weak<D>` payload.
pub(super) fn contains_shared_or_weak(ty: &HirType) -> bool {
    match ty {
        HirType::HeapShared(_) | HirType::HeapWeak(_) => true,
        HirType::HeapOwned(inner) | HirType::Borrow(inner) | HirType::Nullable(inner) => {
            contains_shared_or_weak(inner)
        }
        HirType::ArenaRef(inner, _) => contains_shared_or_weak(inner),
        HirType::Array { elem, .. } => contains_shared_or_weak(elem),
        HirType::I8
        | HirType::I16
        | HirType::I32
        | HirType::I64
        | HirType::F32
        | HirType::F64
        | HirType::Bool
        | HirType::Char
        | HirType::Unit
        | HirType::Error
        | HirType::String
        | HirType::Tuple(_)
        | HirType::Function(_)
        | HirType::Task(_)
        | HirType::Future(_)
        | HirType::Range(_)
        | HirType::Vec { .. }
        | HirType::Ptr(_)
        | HirType::TypeParam(_)
        | HirType::User(_) => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axle_diagnostics::Span;
    use axle_hir::{
        HirBlock, HirCallExpr, HirCallTarget, HirExpr, HirExprKind, HirFunction, HirFunctionKind,
        HirNodeId, HirParameter, HirStmt, HirStmtKind, ParamId,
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
        }
    }

    fn heap_shared_field(name: &str, class: TypeId) -> HirField {
        HirField {
            name: name.into(),
            ty: HirType::HeapShared(Box::new(HirType::User(class))),
            span: sp(),
        }
    }

    fn param(name: &str, ty: HirType) -> HirParameter {
        HirParameter {
            id: ParamId::new(0),
            name: name.into(),
            ty,
            ownership: axle_common::OwnershipKind::Borrowed,
            span: sp(),
            container_move: Default::default(),
            slot_class: Default::default(),
            abi_attrs: Default::default(),
        }
    }

    fn leaf_fn(id: u32, name: &str, params: Vec<HirParameter>) -> HirFunction {
        HirFunction {
            id: axle_hir::FunctionId::new(id),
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
            id: axle_hir::FunctionId::new(0),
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
            id: axle_hir::FunctionId::new(1),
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
            id: axle_hir::FunctionId::new(1),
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
        // A `native fn` parameter is the FFI thread channel this analysis
        // cannot see through — the class stays conservatively atomic.
        let mut p = HirProgram::new();
        let node = p.push_type(class_def("Node", vec![]));
        p.push_function(HirFunction {
            id: axle_hir::FunctionId::new(0),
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
            id: axle_hir::FunctionId::new(1),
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
}

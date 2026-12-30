//! Owned-child arena placement — the arena twin of [`super::owned_stack`], planned
//! once per body before [`super::arena::promote_arena_allocations`] reads the
//! frame-escape fixpoint.
//!
//! A container's synthesised destructor releases its owned children with
//! `libc::free`, and one destructor serves every allocation of the class. A child
//! may therefore live in the arena only at a site where that destructor never
//! runs. An inlined container is such a site once the arena takes it: it registers
//! no finalizer, so the rewind that reclaims the container reclaims its children
//! with it, and the children are promoted to the arena beside it, all or nothing.
//!
//! The plan is a promise the arena pass keeps or breaks as a whole. The container
//! it names is promoted exactly when it does not escape the frame, and every child
//! it holds is tied to the container's local, so a container that escapes keeps
//! its children on the heap and its destructor.
//!
//! What the plan refuses keeps the heap path. A container that is not an inlined
//! site calls its constructor, which stores through `self` where nothing ties the
//! child to a tier; the rest is the gate [`super::owned_graph`] holds for both
//! twins.

use std::collections::HashSet;

use axle_hir_core::ids::LocalId;

use axle_hir::stmt::HirBlock;

use super::owned_graph::{ContainerTier, OwnedGraphInputs, OwnedGraphScan};

/// The inlined containers of one body whose owned children live in the arena.
///
/// Keyed by binding, not by allocation node: a binding is unique in its function,
/// where synthesised and spliced nodes share an id and a refused container would
/// read as an admitted one.
#[derive(Default)]
pub(super) struct ArenaChildHosts {
    /// The containers' bindings. A store of an owned object through one is held
    /// by it rather than escaping the frame, and the container's own site is
    /// promoted with nothing to register.
    pub locals: HashSet<LocalId>,
}

impl ArenaChildHosts {
    /// Plan `block` against the gate both twins share.
    pub(super) fn of_block(block: &HirBlock, inputs: &OwnedGraphInputs<'_>) -> Self {
        let locals = OwnedGraphScan::of_block(block, ContainerTier::Arena)
            .plan(inputs)
            .iter()
            .map(|planned| planned.container.local)
            .collect();
        ArenaChildHosts { locals }
    }
}

#[cfg(test)]
mod tests {
    use axle_common::{Mutability, OwnershipKind};
    use axle_diagnostics::Span;
    use axle_hir_core::ids::{FunctionId, HirNodeId, LocalId, ParamId, TypeId};
    use axle_hir_core::naming::Visibility;
    use axle_hir_core::positions::FieldIndex;
    use axle_hir_core::ty::HirType;
    use axle_hir_core::verdict::{AccessBytes, CtorDisposition, HirAllocStrategy, HirFunctionKind};

    use axle_hir::expr::{HirAllocation, HirAssignExpr, HirExpr, HirExprKind, HirLValue};
    use axle_hir::program::{HirField, HirFunction, HirParameter, HirProgram, HirTypeDef};
    use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind, HirVariableDecl};

    use axle_sema_facts::ownership::retention::OwnershipFacts;

    use super::super::arena::promote_arena_allocations;
    use crate::hir_passes::synth_destructors;

    const OWNER: TypeId = TypeId::new(0);
    const LEAF: TypeId = TypeId::new(1);
    /// A second container class with `OWNER`'s layout, so a store into one is not
    /// a store into the other (the field overwrite verdict is per class).
    const REFUSED_OWNER: TypeId = TypeId::new(2);
    const CONTAINER: LocalId = LocalId::new(0);
    const CHILD_FIELD: u32 = 0;
    const SCALAR_FIELD: u32 = 1;
    const SCALAR_VALUE: i128 = 7;
    /// The statements after the container's declaration begin at this index.
    const FIRST_STORE: usize = 1;

    fn sp() -> Span {
        Span::dummy()
    }

    /// Hands out node ids that never collide, across every function of a fixture.
    #[derive(Default)]
    struct Ids {
        issued: u32,
    }

    impl Ids {
        fn next(&mut self) -> HirNodeId {
            self.issued += 1;
            HirNodeId::new(self.issued)
        }
    }

    fn owned(class: TypeId) -> HirType {
        HirType::HeapOwned(Box::new(HirType::User(class)))
    }

    fn node(ids: &mut Ids, ty: HirType, kind: HirExprKind) -> HirExpr {
        HirExpr::new(ids.next(), sp(), ty, kind)
    }

    fn allocation(ids: &mut Ids, class: TypeId, ctor: CtorDisposition) -> HirExpr {
        let payload = HirAllocation {
            escape: Default::default(),
            ctor,
            ty: class,
            args: vec![],
            strategy: HirAllocStrategy::default(),
            unwind: Default::default(),
            ctor_fid: None,
        };
        node(ids, owned(class), HirExprKind::HeapAlloc(payload))
    }

    fn container_read(ids: &mut Ids) -> HirExpr {
        read_of(ids, CONTAINER)
    }

    fn read_of(ids: &mut Ids, local: LocalId) -> HirExpr {
        node(ids, owned(OWNER), HirExprKind::Local(local))
    }

    /// `receiver.field#index = value;` into an `OWNER`.
    fn store(ids: &mut Ids, receiver: HirExpr, index: u32, value: HirExpr) -> HirStmt {
        store_into(ids, OWNER, receiver, index, value)
    }

    /// `receiver.field#index = value;` where the field belongs to `origin`.
    fn store_into(
        ids: &mut Ids,
        origin: TypeId,
        receiver: HirExpr,
        index: u32,
        value: HirExpr,
    ) -> HirStmt {
        let target = HirLValue::Field {
            receiver: Box::new(receiver),
            index: FieldIndex::new(index),
            origin,
            bytes: AccessBytes::default(),
        };
        let assign = node(
            ids,
            HirType::Unit,
            HirExprKind::Assign(HirAssignExpr {
                target,
                value: Box::new(value),
            }),
        );
        HirStmt::new(HirStmtKind::Expression(assign), sp())
    }

    /// The two stores `ctor_inline` leaves after the container's declaration: a
    /// fresh leaf into field 0 and a scalar into field 1.
    fn splice_stores(ids: &mut Ids) -> Vec<HirStmt> {
        let receiver = container_read(ids);
        let child = allocation(ids, LEAF, CtorDisposition::Invoked);
        let first = store(ids, receiver, CHILD_FIELD, child);
        let receiver = container_read(ids);
        let scalar = node(ids, HirType::I32, HirExprKind::IntLiteral(SCALAR_VALUE));
        let second = store(ids, receiver, SCALAR_FIELD, scalar);
        vec![first, second]
    }

    /// One fixture: the class layouts, the body that follows the container's
    /// declaration, and whatever else the program holds.
    struct Scenario {
        owner_fields: Vec<HirType>,
        leaf_has_destructor: bool,
        container_ctor: CtorDisposition,
        /// The node id forced onto the first container's allocation, when a test
        /// needs it to collide with another site's.
        container_site_id: Option<HirNodeId>,
        /// Classes registered as stdlib handles.
        stdlib_handles: Vec<TypeId>,
        body: Vec<HirStmt>,
        other_functions: Vec<HirFunction>,
    }

    impl Scenario {
        /// A `Owner { child : Leaf, n : i32 }` container, spliced, whose body does
        /// nothing but fill it.
        fn spliced(ids: &mut Ids) -> Self {
            Scenario {
                owner_fields: vec![owned(LEAF), HirType::I32],
                leaf_has_destructor: false,
                container_ctor: CtorDisposition::InlinedAtSite,
                container_site_id: None,
                stdlib_handles: Vec::new(),
                body: splice_stores(ids),
                other_functions: Vec::new(),
            }
        }

        fn class(name: &str, field_types: Vec<HirType>) -> HirTypeDef {
            HirTypeDef::Class {
                name: name.into(),
                base: None,
                traits: Vec::new(),
                fields: field_types
                    .into_iter()
                    .enumerate()
                    .map(|(position, ty)| HirField {
                        name: format!("f{position}"),
                        ty,
                        span: sp(),
                        visibility: Visibility::Public,
                    })
                    .collect(),
                methods: Vec::new(),
                type_params: Vec::new(),
                type_args: Vec::new(),
                template_id: None,
                span: sp(),
                facts: Default::default(),
            }
        }

        /// Build the program, run the destructor synthesis and the arena pass in
        /// the order the pipeline does.
        fn promoted(self, ids: &mut Ids) -> HirProgram {
            let mut program = HirProgram::new();
            program.stdlib_handle_classes.extend(self.stdlib_handles);
            program
                .types
                .push((OWNER, Self::class("Owner", self.owner_fields.clone())));
            program.types.push((LEAF, Self::class("Leaf", Vec::new())));
            program.types.push((
                REFUSED_OWNER,
                Self::class("RefusedOwner", self.owner_fields),
            ));
            let declaration = {
                let mut init = allocation(ids, OWNER, self.container_ctor);
                if let Some(id) = self.container_site_id {
                    init.id = id;
                }
                HirStmt::new(
                    HirStmtKind::VariableDecl(HirVariableDecl {
                        local: CONTAINER,
                        name: "p".into(),
                        ty: owned(OWNER),
                        init: Some(init),
                        mutability: Mutability::Mutable,
                    }),
                    sp(),
                )
            };
            let mut stmts = vec![declaration];
            stmts.extend(self.body);
            program.push_function(HirFunction {
                kind: HirFunctionKind::Free,
                id: FunctionId::new(0),
                name: "f".into(),
                body: HirBlock::new(stmts, sp()),
                span: sp(),
                ..Default::default()
            });
            for function in self.other_functions {
                program.push_function(function);
            }
            if self.leaf_has_destructor {
                program.push_function(HirFunction {
                    kind: HirFunctionKind::Destructor {
                        class: LEAF,
                        self_param: ParamId::new(0),
                    },
                    id: FunctionId::new(10),
                    name: "Leaf::__dtor".into(),
                    body: HirBlock::new(vec![], sp()),
                    span: sp(),
                    ..Default::default()
                });
            }
            synth_destructors::run(&mut program);
            let facts = OwnershipFacts::build(&program);
            promote_arena_allocations(&mut program, &facts);
            program
        }
    }

    /// The container's initialiser after the pass.
    fn container_init(program: &HirProgram) -> &HirExpr {
        let HirStmtKind::VariableDecl(decl) = &program.functions[0].body.stmts[0].kind else {
            panic!("the fixture declares the container first");
        };
        decl.init
            .as_ref()
            .expect("the container has an initialiser")
    }

    /// The value the store at `stmt_index` places, after the pass.
    fn stored_value(program: &HirProgram, stmt_index: usize) -> &HirExpr {
        let HirStmtKind::Expression(expr) = &program.functions[0].body.stmts[stmt_index].kind
        else {
            panic!("the fixture holds a store at {stmt_index}");
        };
        let HirExprKind::Assign(assign) = &expr.kind else {
            panic!("the statement at {stmt_index} is an assignment");
        };
        &assign.value
    }

    /// The finalizer an arena container registered, or a failure naming the kind
    /// it took instead.
    fn arena_finalizer(container: &HirExpr) -> Option<FunctionId> {
        let HirExprKind::ArenaAlloc(arena) = &container.kind else {
            panic!(
                "the container must reach the arena, found {:?}",
                container.kind
            );
        };
        arena.finalizer
    }

    fn is_arena(expr: &HirExpr) -> bool {
        matches!(expr.kind, HirExprKind::ArenaAlloc(_))
    }

    fn is_heap(expr: &HirExpr) -> bool {
        matches!(expr.kind, HirExprKind::HeapAlloc(_))
    }

    /// A container the plan admits goes to the arena with no finalizer, and its
    /// child goes with it: the rewind reclaims what the destructor would have
    /// freed, so a registered destructor here would free an arena block.
    #[test]
    fn test_spliced_container_children_promote_to_the_arena_with_no_finalizer() {
        let mut ids = Ids::default();
        let program = Scenario::spliced(&mut ids).promoted(&mut ids);
        assert_eq!(arena_finalizer(container_init(&program)), None);
        assert!(is_arena(stored_value(&program, FIRST_STORE)));
    }

    /// The same container built by a real constructor call keeps the heap path:
    /// the stores that fill it sit inside the constructor, where nothing ties the
    /// child to a tier, and the destructor it registers frees them.
    #[test]
    fn test_unspliced_container_registers_its_destructor_and_keeps_its_child_on_the_heap() {
        let mut ids = Ids::default();
        let scenario = Scenario {
            container_ctor: CtorDisposition::Invoked,
            ..Scenario::spliced(&mut ids)
        };
        let program = scenario.promoted(&mut ids);
        assert!(arena_finalizer(container_init(&program)).is_some());
        assert!(is_heap(stored_value(&program, FIRST_STORE)));
    }

    /// A child whose class has a destructor of its own is a graph the rewind
    /// would not tear down.
    #[test]
    fn test_child_with_a_destructor_keeps_the_heap_and_the_finalizer() {
        let mut ids = Ids::default();
        let scenario = Scenario {
            leaf_has_destructor: true,
            ..Scenario::spliced(&mut ids)
        };
        let program = scenario.promoted(&mut ids);
        assert!(arena_finalizer(container_init(&program)).is_some());
        assert!(is_heap(stored_value(&program, FIRST_STORE)));
    }

    /// A nullable owned field is released under a null guard by the same
    /// destructor, so its child stays with that destructor.
    #[test]
    fn test_nullable_child_field_keeps_the_heap_and_the_finalizer() {
        let mut ids = Ids::default();
        let scenario = Scenario {
            owner_fields: vec![HirType::Nullable(Box::new(owned(LEAF))), HirType::I32],
            ..Scenario::spliced(&mut ids)
        };
        let program = scenario.promoted(&mut ids);
        assert!(arena_finalizer(container_init(&program)).is_some());
        assert!(is_heap(stored_value(&program, FIRST_STORE)));
    }

    /// A second store into the child field is released by the field-store
    /// reclaim, which cannot take an arena block.
    #[test]
    fn test_reassigned_child_field_keeps_the_heap_and_the_finalizer() {
        let mut ids = Ids::default();
        let mut scenario = Scenario::spliced(&mut ids);
        let receiver = container_read(&mut ids);
        let replacement = allocation(&mut ids, LEAF, CtorDisposition::Invoked);
        scenario
            .body
            .push(store(&mut ids, receiver, CHILD_FIELD, replacement));
        let program = scenario.promoted(&mut ids);
        assert!(arena_finalizer(container_init(&program)).is_some());
        assert!(is_heap(stored_value(&program, FIRST_STORE)));
    }

    /// A container that leaves the frame stays on the heap with its destructor,
    /// and the child it holds goes nowhere the destructor cannot reach.
    #[test]
    fn test_escaping_container_keeps_the_container_and_its_child_on_the_heap() {
        let mut ids = Ids::default();
        let mut scenario = Scenario::spliced(&mut ids);
        let returned = container_read(&mut ids);
        scenario
            .body
            .push(HirStmt::new(HirStmtKind::Return(Some(returned)), sp()));
        let program = scenario.promoted(&mut ids);
        assert!(is_heap(container_init(&program)));
        assert!(is_heap(stored_value(&program, FIRST_STORE)));
    }

    /// A field that is neither a primitive nor an owned child is something the
    /// elided destructor would leak.
    #[test]
    fn test_container_holding_a_string_keeps_the_heap_and_the_finalizer() {
        let mut ids = Ids::default();
        let scenario = Scenario {
            owner_fields: vec![owned(LEAF), HirType::String],
            ..Scenario::spliced(&mut ids)
        };
        let program = scenario.promoted(&mut ids);
        assert!(arena_finalizer(container_init(&program)).is_some());
        assert!(is_heap(stored_value(&program, FIRST_STORE)));
    }

    /// A store into the field through a parameter anywhere in the program may
    /// land on this container, and frees the child it displaces.
    #[test]
    fn test_field_overwritten_through_a_parameter_keeps_the_heap_and_the_finalizer() {
        let mut ids = Ids::default();
        let mut scenario = Scenario::spliced(&mut ids);
        let parameter = ParamId::new(0);
        let receiver = node(&mut ids, owned(OWNER), HirExprKind::Param(parameter));
        let replacement = allocation(&mut ids, LEAF, CtorDisposition::Invoked);
        let overwrite = store(&mut ids, receiver, CHILD_FIELD, replacement);
        scenario.other_functions.push(HirFunction {
            kind: HirFunctionKind::Free,
            id: FunctionId::new(1),
            name: "replace".into(),
            params: vec![HirParameter {
                id: parameter,
                name: "target".into(),
                ty: owned(OWNER),
                ownership: OwnershipKind::Borrowed,
                span: sp(),
                ..Default::default()
            }],
            body: HirBlock::new(vec![overwrite], sp()),
            span: sp(),
            ..Default::default()
        });
        let program = scenario.promoted(&mut ids);
        assert!(arena_finalizer(container_init(&program)).is_some());
        assert!(is_heap(stored_value(&program, FIRST_STORE)));
    }

    /// The second container of `two_containers_sharing_a_site_id`.
    const SECOND_CONTAINER: LocalId = LocalId::new(1);
    /// The node id every synthesised or spliced site may carry.
    const SHARED_SITE_ID: HirNodeId = HirNodeId::new(0);

    /// `let q = new RefusedOwner()` spliced, its child field stored twice so the
    /// gate refuses it, on an allocation node that carries `SHARED_SITE_ID`.
    fn refused_second_container(ids: &mut Ids) -> Vec<HirStmt> {
        let mut init = allocation(ids, REFUSED_OWNER, CtorDisposition::InlinedAtSite);
        init.id = SHARED_SITE_ID;
        let declaration = HirStmt::new(
            HirStmtKind::VariableDecl(HirVariableDecl {
                local: SECOND_CONTAINER,
                name: "q".into(),
                ty: owned(REFUSED_OWNER),
                init: Some(init),
                mutability: Mutability::Mutable,
            }),
            sp(),
        );
        let read = |ids: &mut Ids| {
            node(
                ids,
                owned(REFUSED_OWNER),
                HirExprKind::Local(SECOND_CONTAINER),
            )
        };
        let mut stmts = vec![declaration];
        for _ in 0..2 {
            let receiver = read(ids);
            let child = allocation(ids, LEAF, CtorDisposition::Invoked);
            stmts.push(store_into(ids, REFUSED_OWNER, receiver, CHILD_FIELD, child));
        }
        let receiver = read(ids);
        let scalar = node(ids, HirType::I32, HirExprKind::IntLiteral(SCALAR_VALUE));
        stmts.push(store_into(
            ids,
            REFUSED_OWNER,
            receiver,
            SCALAR_FIELD,
            scalar,
        ));
        stmts
    }

    /// An admitted container and a refused one of another class whose allocation
    /// nodes carry the same id: the refused one keeps its destructor, because the
    /// verdict belongs to its binding and not to the id the two share.
    #[test]
    fn test_refused_container_sharing_a_site_id_keeps_its_finalizer() {
        let mut ids = Ids::default();
        let mut scenario = Scenario {
            container_site_id: Some(SHARED_SITE_ID),
            ..Scenario::spliced(&mut ids)
        };
        scenario.body.extend(refused_second_container(&mut ids));
        let program = scenario.promoted(&mut ids);
        assert_eq!(arena_finalizer(container_init(&program)), None);
        let HirStmtKind::VariableDecl(second) =
            &program.functions[0].body.stmts[FIRST_STORE + 2].kind
        else {
            panic!("the fixture declares the second container after the first one's stores");
        };
        let second_init = second
            .init
            .as_ref()
            .expect("the second container is initialised");
        assert!(
            arena_finalizer(second_init).is_some(),
            "the refused container must register its destructor"
        );
    }

    /// `let q = p; q.a = new Leaf();` writes through a binding the per-body count
    /// never ties to the container.
    #[test]
    fn test_field_overwritten_through_an_alias_keeps_the_heap_and_the_finalizer() {
        let mut ids = Ids::default();
        let mut scenario = Scenario::spliced(&mut ids);
        let receiver = read_of(&mut ids, SECOND_CONTAINER);
        let replacement = allocation(&mut ids, LEAF, CtorDisposition::Invoked);
        scenario
            .body
            .push(store(&mut ids, receiver, CHILD_FIELD, replacement));
        let program = scenario.promoted(&mut ids);
        assert!(arena_finalizer(container_init(&program)).is_some());
        assert!(is_heap(stored_value(&program, FIRST_STORE)));
    }

    /// A stdlib handle child is an `i64` registry handle, never an arena block.
    #[test]
    fn test_stdlib_handle_child_keeps_the_heap_and_the_finalizer() {
        let mut ids = Ids::default();
        let mut scenario = Scenario::spliced(&mut ids);
        scenario.stdlib_handles = vec![LEAF];
        let program = scenario.promoted(&mut ids);
        assert!(arena_finalizer(container_init(&program)).is_some());
        assert!(is_heap(stored_value(&program, FIRST_STORE)));
    }
}

//! Owned-child stack promotion — after [`super::promoter::StackPromoter`],
//! before [`super::arena::promote_arena_allocations`].
//!
//! An inlined owned container the stack pass made `StackAlloc` is frame-confined,
//! so its single-write owned-heap **leaf** children are too: they belong on the
//! stack, where SROA dissolves them (an arena child would stay opaque and block
//! that). Each such child is rewritten `HeapAlloc`→`StackAlloc` and the container
//! is stamped [`axle_hir::program::HirLocal::frame_reclaims_owned_graph`], which
//! `drop_insertion` reads to elide the container's synthesised destructor. The
//! rewrite and the stamp are all-or-nothing, so a stack pointer never reaches
//! `libc::free`.
//!
//! The rewrite is planned over the whole block first
//! ([`super::owned_graph::OwnedGraphScan`], the gate the arena twin shares) and
//! applied by [`ChildPromoter`] after, so a store that would break the
//! single-write property is seen before any rewrite moves the node.
//!
//! The stamp is a field on the binding, never a program set keyed on
//! `(FunctionId, LocalId)`: the fact is about this binding, and an id-keyed set
//! loses its entry the moment a pass re-materialises the node — a miss there reads
//! exactly like a container that was never elided, and its destructor then frees
//! stack slots.
//!
//! A child qualifies only when its owning field is written exactly once, at the
//! inlined constructor site, by a fresh object of exactly the declared class, and
//! that class carries no destructor — a second store, or a class teardown, means
//! the storage outlives a single frame slot and must stay on the heap. The
//! container itself must hold nothing else a destructor would release: a string
//! or array field would be leaked by the elided destructor.

use std::collections::HashSet;
use std::mem;

use axle_hir_core::ids::LocalId;
use axle_hir_core::positions::FieldIndex;

use axle_hir::expr::{HirExpr, HirExprKind, HirLValue};
use axle_hir::program::HirProgram;
use axle_hir::visitor::{walk_hir_expr_mut, HirVisitMut};

use super::overwritten_fields::OverwrittenFields;
use super::owned_graph::{ContainerTier, OwnedGraphInputs, OwnedGraphScan};
use super::owned_util::ClassTeardowns;

/// Promote the single-write owned-heap leaf children of every frame-confined
/// (`StackAlloc`) inlined container to `StackAlloc`, and record each such
/// container so `drop_insertion` elides its destructor. See the module docs.
pub(super) fn promote_owned_children_to_stack(program: &mut HirProgram) {
    let teardowns = ClassTeardowns::of_program(program);
    let overwritten = OverwrittenFields::of_program(program);
    let HirProgram {
        functions,
        types,
        stdlib_handle_classes,
        ..
    } = program;
    let inputs = OwnedGraphInputs {
        types: types.as_slice(),
        teardowns: &teardowns,
        stdlib_handle_classes: &*stdlib_handle_classes,
        overwritten: &overwritten,
    };

    for f in functions.iter_mut() {
        if !f.is_rewritable_body() {
            continue;
        }
        let plan = OwnedGraphScan::of_block(&f.body, ContainerTier::Stack).plan(&inputs);
        let elided: HashSet<LocalId> = plan.iter().map(|planned| planned.container.local).collect();
        // Stamped on the binding, not a `(FunctionId, LocalId)`-keyed set: a
        // pass that re-materialises the node loses the entry, and the miss
        // reads like a never-elided container whose destructor then frees stack
        // slots.
        for l in f.locals.iter_mut() {
            l.set_frame_reclaims_owned_graph(elided.contains(&l.id));
        }
        let rewrite: HashSet<(LocalId, FieldIndex)> = plan
            .iter()
            .flat_map(|planned| {
                let local = planned.container.local;
                planned
                    .children
                    .iter()
                    .map(move |child| (local, child.index))
            })
            .collect();
        if !rewrite.is_empty() {
            ChildPromoter { rewrite }.visit_block(&mut f.body);
        }
    }
}

/// Rewrites the planned `(local, field_index)` child `HeapAlloc` stores to
/// `StackAlloc`, carrying the shared allocation payload (mirror of
/// [`super::promoter::StackPromoter`]).
struct ChildPromoter {
    rewrite: HashSet<(LocalId, FieldIndex)>,
}

impl HirVisitMut for ChildPromoter {
    fn visit_expr(&mut self, expr: &mut HirExpr) {
        walk_hir_expr_mut(self, expr);
        let HirExprKind::Assign(a) = &mut expr.kind else {
            return;
        };
        let HirLValue::Field {
            receiver, index, ..
        } = &a.target
        else {
            return;
        };
        let HirExprKind::Local(id) = &receiver.peel_casts().kind else {
            return;
        };
        if !self.rewrite.contains(&(*id, *index)) {
            return;
        }
        if matches!(a.value.kind, HirExprKind::HeapAlloc(_)) {
            let old = mem::replace(&mut a.value.kind, HirExprKind::Error);
            if let HirExprKind::HeapAlloc(alloc) = old {
                // Type annotation stays `HeapOwned`: codegen dispatches on
                // kind, and a stack-allocated instance is still an owned value.
                a.value.kind = HirExprKind::StackAlloc(alloc);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use axle_common::Mutability;
    use axle_diagnostics::Span;
    use axle_hir_core::ids::{FunctionId, HirNodeId, ParamId, TypeId};
    use axle_hir_core::naming::Visibility;
    use axle_hir_core::ops::{ArithOp, CompoundOp};
    use axle_hir_core::ty::HirType;
    use axle_hir_core::verdict::{
        AccessBytes, CtorDisposition, HirAllocStrategy, HirFunctionKind, MachineForm,
    };

    use axle_hir::expr::{HirAllocation, HirAssignExpr, HirCompoundExpr};
    use axle_hir::program::{HirField, HirFunction, HirLocal, HirParameter, HirTypeDef};
    use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind, HirVariableDecl};

    use super::super::owned_graph::Refusal;
    use super::*;
    use crate::hir_passes::synth_destructors;

    fn sp() -> Span {
        Span::dummy()
    }

    const PAIR: TypeId = TypeId::new(0);
    const WRAP: TypeId = TypeId::new(1);
    const CONTAINER_SITE: u32 = 10;

    fn wrap_owned_ty() -> HirType {
        HirType::HeapOwned(Box::new(HirType::User(WRAP)))
    }

    fn class(name: &str, fields: Vec<HirField>) -> HirTypeDef {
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

    fn owned_field(name: &str) -> HirField {
        HirField {
            name: name.into(),
            ty: wrap_owned_ty(),
            span: sp(),
            visibility: Visibility::Public,
        }
    }

    fn alloc(id: u32, ty: TypeId, stack: bool, ctor: CtorDisposition) -> HirExpr {
        let payload = HirAllocation {
            escape: Default::default(),
            ctor,
            ty,
            args: vec![],
            strategy: HirAllocStrategy::default(),
            unwind: Default::default(),
            ctor_fid: None,
        };
        let kind = if stack {
            HirExprKind::StackAlloc(payload)
        } else {
            HirExprKind::HeapAlloc(payload)
        };
        HirExpr::new(
            HirNodeId::new(id),
            sp(),
            HirType::HeapOwned(Box::new(HirType::User(ty))),
            kind,
        )
    }

    fn pair_owned_ty() -> HirType {
        HirType::HeapOwned(Box::new(HirType::User(PAIR)))
    }

    /// `receiver.field<index> = new Wrap()` (a `HeapAlloc` store), node-id `child_id`.
    fn store_through(receiver: HirExpr, index: u32, child_id: u32) -> HirStmt {
        let target = HirLValue::Field {
            receiver: Box::new(receiver),
            index: FieldIndex::new(index),
            origin: PAIR,
            bytes: AccessBytes::default(),
        };
        let assign = HirExpr::new(
            HirNodeId::new(child_id),
            sp(),
            wrap_owned_ty(),
            HirExprKind::Assign(HirAssignExpr {
                target,
                value: Box::new(alloc(child_id, WRAP, false, CtorDisposition::Invoked)),
            }),
        );
        HirStmt::new(HirStmtKind::Expression(assign), sp())
    }

    /// `p.field<index> = new Wrap()` through the container's own binding.
    fn field_store(index: u32, child_id: u32) -> HirStmt {
        let receiver = HirExpr::new(
            HirNodeId::new(100 + index),
            sp(),
            pair_owned_ty(),
            HirExprKind::Local(LocalId::new(0)),
        );
        store_through(receiver, index, child_id)
    }

    /// `p.field<index> += new Wrap()` — a compound write to the same slot; the
    /// operator is irrelevant to the count.
    fn field_compound_store(index: u32, child_id: u32) -> HirStmt {
        let target = HirLValue::Field {
            receiver: Box::new(HirExpr::new(
                HirNodeId::new(100 + index),
                sp(),
                HirType::HeapOwned(Box::new(HirType::User(PAIR))),
                HirExprKind::Local(LocalId::new(0)),
            )),
            index: FieldIndex::new(index),
            origin: PAIR,
            bytes: AccessBytes::default(),
        };
        let compound = HirExpr::new(
            HirNodeId::new(child_id),
            sp(),
            wrap_owned_ty(),
            HirExprKind::Compound(HirCompoundExpr {
                exactness: Default::default(),
                op: CompoundOp::Arith(ArithOp::Add),
                target,
                value: Box::new(alloc(child_id, WRAP, false, CtorDisposition::Invoked)),
            }),
        );
        HirStmt::new(HirStmtKind::Expression(compound), sp())
    }

    /// A program with a `Pair { a, b : Wrap }` container built inline at
    /// `local#0` and its two owned children stored through single field
    /// writes. `stores` supplies the child-store statements so a test can vary
    /// the write count.
    fn program_with(stores: Vec<HirStmt>, wrap_has_dtor: bool) -> HirProgram {
        let mut prog = HirProgram::new();
        prog.types.push((
            PAIR,
            class("Pair", vec![owned_field("a"), owned_field("b")]),
        ));
        prog.types.push((WRAP, class("Wrap", vec![])));

        let mut body_stmts = vec![HirStmt::new(
            HirStmtKind::VariableDecl(HirVariableDecl {
                local: LocalId::new(0),
                name: "p".into(),
                ty: HirType::HeapOwned(Box::new(HirType::User(PAIR))),
                init: Some(alloc(
                    CONTAINER_SITE,
                    PAIR,
                    true,
                    CtorDisposition::InlinedAtSite,
                )),
                mutability: Mutability::Mutable,
            }),
            sp(),
        )];
        body_stmts.extend(stores);

        prog.push_function(HirFunction {
            kind: HirFunctionKind::Free,
            id: FunctionId::new(0),
            name: "f".into(),
            body: HirBlock::new(body_stmts, sp()),
            // The binding list the real lowering builds. The elision verdict
            // is stamped on it, so a body without one is a shape sema never
            // produces — and a test built that way would report the verdict
            // missing whatever the pass decided.
            locals: vec![HirLocal::new(
                LocalId::new(0),
                "p".into(),
                HirType::HeapOwned(Box::new(HirType::User(PAIR))),
                sp(),
            )],
            span: sp(),
            ..Default::default()
        });
        if wrap_has_dtor {
            prog.push_function(HirFunction {
                kind: HirFunctionKind::Destructor {
                    class: WRAP,
                    self_param: ParamId::new(0),
                },
                id: FunctionId::new(2),
                name: "Wrap::__dtor".into(),
                body: HirBlock::new(vec![], sp()),
                span: sp(),
                ..Default::default()
            });
        }
        // The destructor `Pair` earns from its owned fields, and the teardown
        // verdicts the gate reads, as the pipeline leaves them.
        synth_destructors::run(&mut prog);
        prog
    }

    fn child_store_kinds(prog: &HirProgram) -> Vec<&'static str> {
        prog.functions[0].body.stmts[1..]
            .iter()
            .map(|s| {
                let HirStmtKind::Expression(e) = &s.kind else {
                    return "?";
                };
                let HirExprKind::Assign(a) = &e.kind else {
                    return "?";
                };
                match a.value.kind {
                    HirExprKind::StackAlloc(_) => "stack",
                    HirExprKind::HeapAlloc(_) => "heap",
                    _ => "?",
                }
            })
            .collect()
    }

    /// The bindings this pass stamped, read back off the nodes themselves.
    fn elided_locals(prog: &HirProgram) -> Vec<LocalId> {
        prog.functions
            .iter()
            .flat_map(|f| f.locals.iter())
            .filter(|l| l.frame_reclaims_owned_graph)
            .map(|l| l.id)
            .collect()
    }

    /// The two single-write owned leaf children of a `StackAlloc` container
    /// become `StackAlloc`, and the container is recorded for dtor elision.
    #[test]
    fn test_owned_children_of_stack_container_promote_to_stack() {
        let mut prog = program_with(vec![field_store(0, 11), field_store(1, 12)], false);
        promote_owned_children_to_stack(&mut prog);
        assert_eq!(child_store_kinds(&prog), vec!["stack", "stack"]);
        assert!(
            elided_locals(&prog).contains(&LocalId::new(0)),
            "the fully-promoted container must be stamped for dtor elision"
        );
    }

    /// A field written more than once fails the atomic single-write gate: NO
    /// owned child of the container promotes, and it is NOT recorded — so
    /// `field_store`'s `libc::free` of the superseded value never hits a
    /// stack pointer.
    #[test]
    fn test_multi_write_owned_field_blocks_promotion() {
        let mut prog = program_with(
            vec![field_store(0, 11), field_store(1, 12), field_store(0, 13)],
            false,
        );
        promote_owned_children_to_stack(&mut prog);
        assert_eq!(child_store_kinds(&prog), vec!["heap", "heap", "heap"]);
        assert!(elided_locals(&prog).is_empty());
    }

    /// The single-write gate counts a compound write as a write: a field
    /// written once plainly and once through `+=` is multi-write, so no child
    /// promotes and the container is not stamped. A scan that counted only
    /// `Assign` passes this shape and hands `field_store`'s free a stack
    /// pointer.
    #[test]
    fn test_compound_rewrite_of_owned_field_blocks_promotion() {
        let mut prog = program_with(
            vec![
                field_store(0, 11),
                field_store(1, 12),
                field_compound_store(0, 13),
            ],
            false,
        );
        promote_owned_children_to_stack(&mut prog);
        assert_eq!(child_store_kinds(&prog)[..2].to_vec(), vec!["heap", "heap"]);
        assert!(elided_locals(&prog).is_empty());
    }

    /// A child whose own class carries a destructor is a non-leaf owned graph:
    /// the container fails the gate (its dtor must run), so nothing promotes.
    #[test]
    fn test_non_leaf_child_blocks_promotion() {
        let mut prog = program_with(vec![field_store(0, 11), field_store(1, 12)], true);
        promote_owned_children_to_stack(&mut prog);
        assert_eq!(child_store_kinds(&prog), vec!["heap", "heap"]);
        assert!(elided_locals(&prog).is_empty());
    }

    /// A container the stack pass left as `HeapAlloc` (it escaped) is not a
    /// frame-confined owner: its children stay heap and it is not recorded.
    #[test]
    fn test_heap_container_children_stay_heap() {
        let mut prog = program_with(vec![field_store(0, 11), field_store(1, 12)], false);
        // Flip the container init back to HeapAlloc (an escaping container).
        let HirStmtKind::VariableDecl(d) = &mut prog.functions[0].body.stmts[0].kind else {
            unreachable!("fixture inserted a VariableDecl first");
        };
        let init = d.init.as_mut().expect("fixture set an init");
        let HirExprKind::StackAlloc(a) = mem::replace(&mut init.kind, HirExprKind::Error) else {
            unreachable!("fixture built a StackAlloc container");
        };
        init.kind = HirExprKind::HeapAlloc(a);
        promote_owned_children_to_stack(&mut prog);
        assert_eq!(child_store_kinds(&prog), vec!["heap", "heap"]);
        assert!(elided_locals(&prog).is_empty());
    }

    /// `p.field<index> = <value>` where the value is a read of an existing local,
    /// not a fresh allocation: the store hands the container a child it does not
    /// own alone, so nothing about the container may be elided.
    fn field_store_from_local(index: u32) -> HirStmt {
        let target = HirLValue::Field {
            receiver: Box::new(HirExpr::new(
                HirNodeId::new(100 + index),
                sp(),
                HirType::HeapOwned(Box::new(HirType::User(PAIR))),
                HirExprKind::Local(LocalId::new(0)),
            )),
            index: FieldIndex::new(index),
            origin: PAIR,
            bytes: AccessBytes::default(),
        };
        let value = HirExpr::new(
            HirNodeId::new(200 + index),
            sp(),
            wrap_owned_ty(),
            HirExprKind::Local(LocalId::new(1)),
        );
        let assign = HirExpr::new(
            HirNodeId::new(300 + index),
            sp(),
            wrap_owned_ty(),
            HirExprKind::Assign(HirAssignExpr {
                target,
                value: Box::new(value),
            }),
        );
        HirStmt::new(HirStmtKind::Expression(assign), sp())
    }

    /// The gate needs every owned field written. A container whose second owned
    /// field is never stored has an unknown tier for it, so the first child may
    /// not move to the stack either.
    #[test]
    fn test_unwritten_owned_field_blocks_promotion_of_the_written_one() {
        let mut prog = program_with(vec![field_store(0, 11)], false);
        promote_owned_children_to_stack(&mut prog);
        assert_eq!(child_store_kinds(&prog), vec!["heap"]);
        assert!(elided_locals(&prog).is_empty());
    }

    /// A field fed from an existing local is not a fresh leaf: the single-write
    /// gate passes, but the leaf-class gate refuses it and the container stays heap.
    #[test]
    fn test_field_fed_from_a_local_blocks_promotion() {
        let mut prog = program_with(vec![field_store(0, 11), field_store_from_local(1)], false);
        promote_owned_children_to_stack(&mut prog);
        assert!(elided_locals(&prog).is_empty());
    }

    /// Only an inlined constructor site makes the container frame-confined. A
    /// stack container built by a real call keeps its children on the heap.
    #[test]
    fn test_container_built_by_a_call_keeps_its_children_heap() {
        let mut prog = program_with(vec![field_store(0, 11), field_store(1, 12)], false);
        let HirStmtKind::VariableDecl(d) = &mut prog.functions[0].body.stmts[0].kind else {
            unreachable!("fixture inserted a VariableDecl first");
        };
        let init = d.init.as_mut().expect("fixture set an init");
        let HirExprKind::StackAlloc(a) = &mut init.kind else {
            unreachable!("fixture built a StackAlloc container");
        };
        a.ctor = CtorDisposition::Invoked;
        promote_owned_children_to_stack(&mut prog);
        assert_eq!(child_store_kinds(&prog), vec!["heap", "heap"]);
        assert!(elided_locals(&prog).is_empty());
    }

    /// A machine is not the author's synchronous body: its locals live in a
    /// coroutine frame that outlives every suspension, so no child moves to a stack
    /// slot in it.
    #[test]
    fn test_machine_body_container_children_stay_heap() {
        let mut prog = program_with(vec![field_store(0, 11), field_store(1, 12)], false);
        prog.functions[0].set_machine(MachineForm::Unlowered);
        promote_owned_children_to_stack(&mut prog);
        assert_eq!(child_store_kinds(&prog), vec!["heap", "heap"]);
        assert!(elided_locals(&prog).is_empty());
    }

    /// A function `replace` whose body is `target.field0 = new Wrap()` through
    /// the receiver `receiver`.
    fn overwriting_function(id: u32, receiver: HirExpr, kind: HirFunctionKind) -> HirFunction {
        HirFunction {
            kind,
            id: FunctionId::new(id),
            name: "replace".into(),
            params: vec![HirParameter {
                id: ParamId::new(0),
                name: "target".into(),
                ty: pair_owned_ty(),
                ..Default::default()
            }],
            body: HirBlock::new(vec![store_through(receiver, 0, 900 + id)], sp()),
            span: sp(),
            ..Default::default()
        }
    }

    fn assert_container_keeps_heap(prog: &HirProgram) {
        assert_eq!(child_store_kinds(prog), vec!["heap", "heap"]);
        assert!(elided_locals(prog).is_empty());
    }

    /// A store through a parameter anywhere in the program may land on this
    /// container and frees the stack child it displaces.
    #[test]
    fn test_field_overwritten_through_a_parameter_keeps_the_heap() {
        let mut prog = program_with(vec![field_store(0, 11), field_store(1, 12)], false);
        let receiver = HirExpr::new(
            HirNodeId::new(901),
            sp(),
            pair_owned_ty(),
            HirExprKind::Param(ParamId::new(0)),
        );
        prog.push_function(overwriting_function(7, receiver, HirFunctionKind::Free));
        promote_owned_children_to_stack(&mut prog);
        assert_container_keeps_heap(&prog);
    }

    /// `let q = p; q.a = new Wrap();` writes through a binding the per-body count
    /// never ties to the container.
    #[test]
    fn test_field_overwritten_through_an_alias_keeps_the_heap() {
        let alias = HirExpr::new(
            HirNodeId::new(902),
            sp(),
            pair_owned_ty(),
            HirExprKind::Local(LocalId::new(1)),
        );
        let mut prog = program_with(
            vec![
                field_store(0, 11),
                field_store(1, 12),
                store_through(alias, 0, 13),
            ],
            false,
        );
        promote_owned_children_to_stack(&mut prog);
        assert_eq!(child_store_kinds(&prog)[..2].to_vec(), vec!["heap", "heap"]);
        assert!(elided_locals(&prog).is_empty());
    }

    /// A method storing `self.a = …` replaces the child of whichever container it
    /// is called on.
    #[test]
    fn test_field_overwritten_by_a_method_keeps_the_heap() {
        let mut prog = program_with(vec![field_store(0, 11), field_store(1, 12)], false);
        let receiver = HirExpr::new(
            HirNodeId::new(903),
            sp(),
            pair_owned_ty(),
            HirExprKind::SelfExpr,
        );
        let method = HirFunctionKind::Method {
            class: PAIR,
            self_param: ParamId::new(0),
        };
        prog.push_function(overwriting_function(8, receiver, method));
        promote_owned_children_to_stack(&mut prog);
        assert_container_keeps_heap(&prog);
    }

    /// A stdlib handle class is an `i64` registry handle, never a real struct a
    /// stack slot could hold.
    #[test]
    fn test_stdlib_handle_container_keeps_the_heap() {
        let mut prog = program_with(vec![field_store(0, 11), field_store(1, 12)], false);
        prog.stdlib_handle_classes.insert(PAIR);
        promote_owned_children_to_stack(&mut prog);
        assert_container_keeps_heap(&prog);
    }

    #[test]
    fn test_stdlib_handle_child_keeps_the_heap() {
        let mut prog = program_with(vec![field_store(0, 11), field_store(1, 12)], false);
        prog.stdlib_handle_classes.insert(WRAP);
        promote_owned_children_to_stack(&mut prog);
        assert_container_keeps_heap(&prog);
    }

    /// The gate's reason for the first container of `prog`'s only function.
    fn refusal_of(prog: &HirProgram) -> Option<Refusal> {
        let teardowns = ClassTeardowns::of_program(prog);
        let overwritten = OverwrittenFields::of_program(prog);
        let inputs = OwnedGraphInputs {
            types: prog.types.as_slice(),
            teardowns: &teardowns,
            stdlib_handle_classes: &prog.stdlib_handle_classes,
            overwritten: &overwritten,
        };
        let scan = OwnedGraphScan::of_block(&prog.functions[0].body, ContainerTier::Stack);
        scan.verdicts(&inputs).remove(0).err()
    }

    #[test]
    fn test_gate_admits_a_container_written_only_at_construction() {
        let prog = program_with(vec![field_store(0, 11), field_store(1, 12)], false);
        assert_eq!(refusal_of(&prog), None);
    }

    #[test]
    fn test_gate_names_the_overwrite_that_refused_the_container() {
        let mut prog = program_with(vec![field_store(0, 11), field_store(1, 12)], false);
        let receiver = HirExpr::new(
            HirNodeId::new(905),
            sp(),
            pair_owned_ty(),
            HirExprKind::Param(ParamId::new(0)),
        );
        prog.push_function(overwriting_function(7, receiver, HirFunctionKind::Free));
        assert_eq!(refusal_of(&prog), Some(Refusal::FieldOverwritten));
    }

    #[test]
    fn test_gate_names_the_child_teardown_that_refused_the_container() {
        let prog = program_with(vec![field_store(0, 11), field_store(1, 12)], true);
        assert_eq!(refusal_of(&prog), Some(Refusal::ChildNeedsTeardown));
    }

    #[test]
    fn test_gate_names_the_second_write_that_refused_the_container() {
        let prog = program_with(
            vec![field_store(0, 11), field_store(1, 12), field_store(0, 13)],
            false,
        );
        assert_eq!(refusal_of(&prog), Some(Refusal::FieldNotSingleFreshObject));
    }

    #[test]
    fn test_gate_names_the_stdlib_handle_that_refused_the_container() {
        let mut prog = program_with(vec![field_store(0, 11), field_store(1, 12)], false);
        prog.stdlib_handle_classes.insert(WRAP);
        assert_eq!(refusal_of(&prog), Some(Refusal::StdlibHandle));
    }
}

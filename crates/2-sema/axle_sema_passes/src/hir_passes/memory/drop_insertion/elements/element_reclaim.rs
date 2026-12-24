//! The two sets of array places an element store may release: one per body, one
//! per program.
//!
//! Entry: a body (a local array) or the whole program (a `T[]` field), plus the
//! destructor registry and the callee facts the driver already holds. Exit: the
//! array places whose slots are written, never read — the evidence
//! `walk/element_store.rs` needs before it may release the object a store
//! displaces. The rows of both sets live in `reclaim_proof.rs`, because both are
//! the same walk over different candidates; the teardown proof
//! (`elem_disqualifier.rs`) is a separate walk that shares only the lend row
//! and the list of kinds without a row.
//!
//! # Why two sets
//!
//! A local array is written and read inside one body, so its proof is the
//! body's. A field is written in one function and could be read in another, so
//! no per-body walk can answer it: `FieldElementOwners` runs over every user
//! function and a single refused appearance keeps the field out.
//!
//! # Why this is stronger than the teardown proof
//!
//! `elements/elem_ownership.rs` answers at scope exit, when every read of a slot
//! has already happened and an alias parked in a local (`let k = arr[i]`) is
//! harmless. A release at the **store** runs mid-scope, and anything that still
//! names the displaced object would dangle from that statement on. Hence the
//! stricter rows — and the same direction on doubt: a refused place keeps the
//! teardown walk and leaks what a store overwrites, never a second release.
//!
//! A **field** place is keyed `(origin, index)` and only on a standalone class,
//! so one key names exactly one physical slot: an upcast or a subclass cannot
//! alias it through a view this walk never saw.

use std::collections::HashSet;

use axle_common::OwnershipKind;
use axle_hir_core::ids::{LocalId, ParamId, TypeId};
use axle_hir_core::ty::{ArraySize, ElementClassFacts, HirType};
use axle_hir_core::verdict::{ArrayElementCleanup, ElementOwnership, FieldSlot, HirFunctionKind};

use axle_hir::program::{HirFunction, HirProgram, HirTypeDef};
use axle_hir::visitor::walk_hir_function;

use axle_sema_facts::ownership::reclaim::{clean_move_in_locals, CleanMoveIns};
use axle_sema_facts::ownership::retention::OwnershipFacts;
use axle_sema_facts::place::escape::{
    inert_value_types, trivial_struct_types, FrameEscapes, FrameFacts,
};

use crate::hir_passes::memory::drop_insertion::elements::binding_life::BindingLife;
use crate::hir_passes::memory::drop_insertion::elements::reclaim_proof::{
    OwnershipScan, Place, ReadPolicy,
};
use crate::hir_passes::memory::drop_insertion::program::callee_returns::{
    CalleeReturns, TraitDispatch,
};
use crate::hir_passes::memory::drop_insertion::program::returns_fresh::ReturnedStorage;

/// What a field's element proof reads about the program, every table derived
/// by its caller.
#[derive(Clone, Copy)]
pub(in super::super) struct ElementProofInputs<'a> {
    pub(in super::super) program: &'a HirProgram,
    pub(in super::super) ownership: &'a OwnershipFacts,
    pub(in super::super) returns_fresh: &'a [ReturnedStorage],
    pub(in super::super) dispatch: &'a TraitDispatch,
    pub(in super::super) clean_move_ins: &'a CleanMoveIns,
}

/// The `T[]` fields of the program whose element slots are written, never read.
#[derive(Default)]
pub(in super::super) struct FieldElementOwners {
    owners: HashSet<FieldSlot>,
}

impl FieldElementOwners {
    /// The fields of `program` whose element slots nothing ever reads.
    pub(in super::super) fn of(inputs: ElementProofInputs, destructors: &HashSet<TypeId>) -> Self {
        Self::prove(
            inputs,
            &field_candidates(inputs.program, destructors),
            ReadPolicy::NonEscapingBinding,
        )
    }

    /// The subset of `fields` whose element slots nothing ever reads.
    ///
    /// A displaced **buffer** is released mid-scope, where the author may
    /// already have moved each element into another owned buffer — the grow
    /// idiom `bigger[i] = old[i]`. No pass tracks a move at element
    /// granularity, so releasing the displaced slots would free an element the
    /// new buffer owns. A field whose slots are never read cannot have been
    /// moved out, and only that field may keep its element walk.
    pub(in super::super) fn never_read(
        inputs: ElementProofInputs,
        fields: &HashSet<FieldSlot>,
    ) -> Self {
        Self::prove(inputs, fields, ReadPolicy::Strict)
    }

    fn prove(
        inputs: ElementProofInputs,
        fields: &HashSet<FieldSlot>,
        read_policy: ReadPolicy,
    ) -> Self {
        let ElementProofInputs {
            program,
            ownership,
            returns_fresh,
            dispatch,
            clean_move_ins,
        } = inputs;
        if fields.is_empty() {
            return Self::default();
        }
        let trivial = trivial_struct_types(program);
        let inert = inert_value_types(program);
        let candidates: HashSet<Place> = fields
            .iter()
            .map(|slot| Place::Field {
                origin: slot.origin,
                index: slot.index,
            })
            .collect();
        let mut rejected: HashSet<Place> = HashSet::new();
        for f in program.iter_user_functions() {
            // A synthesised destructor, a user `drop()`, or a carried generic
            // body reads the field by design. None is a name a user store could
            // dangle, so none may disqualify the place.
            if matches!(f.kind, HirFunctionKind::Destructor { .. }) || f.carried_body {
                continue;
            }
            let own_params: HashSet<ParamId> = f
                .params
                .iter()
                .filter(|p| p.ownership == OwnershipKind::Owned)
                .map(|p| p.id)
                .collect();
            let callees = CalleeReturns {
                facts: ownership,
                proven: returns_fresh,
                dispatch,
            };
            let escapes = (read_policy == ReadPolicy::NonEscapingBinding).then(|| {
                FrameEscapes::of(
                    f,
                    &FrameFacts {
                        is_trivial_struct: &|ty| {
                            matches!(ty, HirType::User(id) if trivial.contains(id))
                        },
                        owns_nothing: &|ty| {
                            matches!(ty, HirType::User(id) if inert.contains(id))
                        },
                        retains_arg: &|target, index| {
                            ownership.retains_arg_or_frames_it(target, index)
                        },
                    },
                )
            });
            let mut scan = OwnershipScan {
                candidates: &candidates,
                callees,
                clean: clean_move_ins.in_body(f),
                rejected: &mut rejected,
                body_returns_unit: matches!(f.return_type, HirType::Unit),
                at_body: true,
                read_policy,
                escapes: escapes.as_ref(),
                own_params: &own_params,
                read_here: HashSet::new(),
                stored_here: HashSet::new(),
                // The strict policy admits no binding, so nothing is tracked.
                bindings: match read_policy {
                    ReadPolicy::NonEscapingBinding => BindingLife::of(f),
                    ReadPolicy::Strict => BindingLife::default(),
                },
            };
            walk_hir_function(&mut scan, f);
            scan.reject_read_then_written();
        }
        Self {
            owners: candidates
                .into_iter()
                .filter(|place| !rejected.contains(place))
                .filter_map(|place| match place {
                    Place::Field { origin, index } => Some(FieldSlot { origin, index }),
                    Place::Local(_) => None,
                })
                .collect(),
        }
    }

    /// `true` when a store into `origin`'s field `index` may release the object
    /// it displaces.
    pub(in super::super) fn owns_field(&self, origin: TypeId, index: u32) -> bool {
        self.owners.contains(&FieldSlot { origin, index })
    }
}

/// The local array bindings of one body whose element slots are written, never
/// read — the per-function half of [`FieldElementOwners`].
pub(in super::super) struct LocalElementOwners {
    owners: HashSet<LocalId>,
}

impl LocalElementOwners {
    /// The subset of `seeds` (the bindings the teardown proof already cleared)
    /// that also clears the stricter reclaim rows.
    ///
    /// The rows only ever refuse a seed, so a body the teardown proof cleared
    /// nothing in is not walked.
    pub(in super::super) fn of(
        f: &HirFunction,
        seeds: &HashSet<LocalId>,
        ownership: &OwnershipFacts,
        returns_fresh: &[ReturnedStorage],
        dispatch: &TraitDispatch,
    ) -> Self {
        if seeds.is_empty() {
            return Self {
                owners: HashSet::new(),
            };
        }
        let candidates: HashSet<Place> = seeds.iter().copied().map(Place::Local).collect();
        let mut rejected: HashSet<Place> = HashSet::new();
        let clean = clean_move_in_locals(f, ownership);
        let own_params: HashSet<ParamId> = f
            .params
            .iter()
            .filter(|p| p.ownership == OwnershipKind::Owned)
            .map(|p| p.id)
            .collect();
        let escapes = FrameEscapes::of(
            f,
            &FrameFacts {
                is_trivial_struct: &|_| false,
                owns_nothing: &|_| false,
                retains_arg: &|target, index| ownership.retains_arg_or_frames_it(target, index),
            },
        );
        let mut scan = OwnershipScan {
            candidates: &candidates,
            callees: CalleeReturns {
                facts: ownership,
                proven: returns_fresh,
                dispatch,
            },
            clean: &clean,
            rejected: &mut rejected,
            body_returns_unit: matches!(f.return_type, HirType::Unit),
            at_body: true,
            read_policy: ReadPolicy::NonEscapingBinding,
            escapes: Some(&escapes),
            own_params: &own_params,
            read_here: HashSet::new(),
            stored_here: HashSet::new(),
            bindings: BindingLife::of(f),
        };
        walk_hir_function(&mut scan, f);
        scan.reject_read_then_written();
        Self {
            owners: seeds
                .iter()
                .copied()
                .filter(|id| !rejected.contains(&Place::Local(*id)))
                .collect(),
        }
    }

    /// `true` when a store into an element of `local` may release the object it
    /// displaces.
    pub(in super::super) fn owns(&self, local: LocalId) -> bool {
        self.owners.contains(&local)
    }
}

/// The declared `T[]` fields whose per-slot teardown releases storage, on a
/// class whose field key names exactly one physical slot.
///
/// A field is keyed `(declaring class, flattened index)`. The HIR records the
/// **static receiver type** as the origin, so a subclass reading an inherited
/// field would carry a different key — which is why a class that is somebody's
/// base is skipped outright.
///
/// A class that merely **has** a base is a different case: its own fields (past
/// the inherited prefix) are reached only through it or its subclasses, and
/// there are none, so the key is unique. Its inherited prefix stays out.
fn field_candidates(program: &HirProgram, destructors: &HashSet<TypeId>) -> HashSet<FieldSlot> {
    let bases: HashSet<TypeId> = program
        .types
        .iter()
        .filter_map(|(tid, _)| program.class_base(*tid))
        .collect();
    let flattened_len = |id: TypeId| program.type_def(id).declared_fields().len();
    let mut out = HashSet::new();
    for (tid, def) in &program.types {
        let (fields, own_from) = match def {
            HirTypeDef::Class { fields, base, .. } => {
                if bases.contains(tid) {
                    continue;
                }
                (fields, base.map(flattened_len).unwrap_or(0))
            }
            HirTypeDef::Struct { fields, .. } => (fields, 0),
            HirTypeDef::Exception { .. }
            | HirTypeDef::Enum { .. }
            | HirTypeDef::Trait { .. }
            | HirTypeDef::Alias { .. } => continue,
        };
        for (index, field) in fields.iter().enumerate().skip(own_from) {
            let HirType::Array {
                size: ArraySize::Dynamic,
                elem,
            } = &field.ty
            else {
                continue;
            };
            let cleanup = ArrayElementCleanup::classify_with_facts(
                elem,
                ElementClassFacts {
                    has_dtor: |class| destructors.contains(&class),
                    is_trait: |id| program.is_trait(id),
                    is_heap_class: |id| {
                        axle_hir::program::is_heap_class(
                            program.types.as_slice(),
                            &program.stdlib_handle_classes,
                            id,
                        )
                    },
                    is_struct_value: |id| {
                        axle_hir::program::is_struct_value(program.types.as_slice(), id)
                    },
                },
                ElementOwnership::owns_objects(),
            );
            if matches!(
                cleanup,
                ArrayElementCleanup::DtorThenFree(_) | ArrayElementCleanup::TraitObject(_)
            ) {
                out.insert(FieldSlot {
                    origin: *tid,
                    index: index as u32,
                });
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use axle_hir_core::verdict::FillElision;
    use std::collections::HashSet;

    use axle_common::DataInit;
    use axle_diagnostics::Span;
    use axle_hir_core::ids::{HirNodeId, LocalId, TypeId};
    use axle_hir_core::naming::Visibility;
    use axle_hir_core::ty::{ArraySize, HirType};
    use axle_hir_core::verdict::{AccessBytes, FrameConfinement, HirAllocStrategy};

    use axle_hir::expr::{
        HirAllocation, HirAssignExpr, HirExpr, HirExprKind, HirFieldExpr, HirIndexExpr, HirLValue,
        HirNewArray,
    };
    use axle_hir::program::{HirField, HirFunction, HirLocal, HirProgram, HirTypeDef};
    use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind};

    use super::*;

    fn sp() -> Span {
        Span::new(0, 1)
    }

    fn expr(ty: HirType, kind: HirExprKind) -> HirExpr {
        HirExpr::new(HirNodeId::new(0), sp(), ty, kind)
    }

    fn big() -> HirType {
        HirType::HeapOwned(Box::new(HirType::User(TypeId::new(1))))
    }

    fn dyn_big() -> HirType {
        HirType::Array {
            size: ArraySize::Dynamic,
            elem: Box::new(big()),
        }
    }

    fn fresh_object() -> HirExpr {
        expr(
            big(),
            HirExprKind::HeapAlloc(HirAllocation {
                ty: TypeId::new(1),
                args: Vec::new(),
                strategy: HirAllocStrategy::default(),
                ctor: Default::default(),
                escape: Default::default(),
                unwind: Default::default(),
                ctor_fid: None,
            }),
        )
    }

    fn int(value: i128) -> HirExpr {
        expr(HirType::I64, HirExprKind::IntLiteral(value))
    }

    fn local(id: LocalId) -> HirExpr {
        expr(dyn_big(), HirExprKind::Local(id))
    }

    fn index(receiver: HirExpr, idx: HirExpr, ty: HirType) -> HirExpr {
        expr(
            ty,
            HirExprKind::Index(HirIndexExpr {
                receiver: Box::new(receiver),
                idx: Box::new(idx),
                idx_signedness: Default::default(),
                check: Default::default(),
                len_source: Default::default(),
                bytes: AccessBytes::default(),
            }),
        )
    }

    /// `arr[idx] = value`
    fn element_store(idx: HirExpr, value: HirExpr) -> HirExpr {
        expr(
            HirType::Unit,
            HirExprKind::Assign(HirAssignExpr {
                target: HirLValue::Index {
                    receiver: Box::new(local(LocalId::new(0))),
                    idx: Box::new(idx),
                    idx_signedness: Default::default(),
                    check: Default::default(),
                    len_source: Default::default(),
                    bytes: AccessBytes::default(),
                },
                value: Box::new(value),
            }),
        )
    }

    fn statement(e: HirExpr) -> HirStmt {
        HirStmt::new(HirStmtKind::Expression(e), sp())
    }

    fn body(stmts: Vec<HirStmt>) -> HirFunction {
        HirFunction {
            name: "f".to_string(),
            body: HirBlock::new(stmts, sp()),
            locals: vec![HirLocal {
                id: LocalId::new(0),
                name: "arr".to_string(),
                ty: dyn_big(),
                span: sp(),
                ..Default::default()
            }],
            span: sp(),
            ..Default::default()
        }
    }

    fn destinations(f: &HirFunction) -> HashSet<u32> {
        let program = HirProgram::new();
        let ownership = OwnershipFacts::build(&program);
        let seeds = HashSet::from([LocalId::new(0)]);
        let owners = LocalElementOwners::of(f, &seeds, &ownership, &[], &TraitDispatch::default());
        let mut out = HashSet::new();
        if owners.owns(LocalId::new(0)) {
            out.insert(LocalId::new(0).0);
        }
        out
    }

    /// A row of statement-position stores with fresh objects is the shape the
    /// reclaim is for: every slot is written, none read.
    #[test]
    fn test_element_reclaim_store_only_body_is_reclaimable() {
        let f = body(vec![
            statement(element_store(int(0), fresh_object())),
            statement(element_store(int(1), fresh_object())),
        ]);
        assert!(destinations(&f).contains(&0));
    }

    /// The rows refine the teardown proof's seeds and never add one: the same
    /// store-only body, unseeded, owns nothing.
    #[test]
    fn test_element_reclaim_unseeded_body_owns_nothing() {
        let f = body(vec![statement(element_store(int(0), fresh_object()))]);
        let ownership = OwnershipFacts::build(&HirProgram::new());
        let owners = LocalElementOwners::of(
            &f,
            &HashSet::new(),
            &ownership,
            &[],
            &TraitDispatch::default(),
        );
        assert!(!owners.owns(LocalId::new(0)));
    }

    /// An element read is a second name for one object; releasing it at a later
    /// overwrite would dangle that name.
    #[test]
    fn test_element_reclaim_element_read_disqualifies() {
        let read = index(local(LocalId::new(0)), int(0), big());
        let f = body(vec![
            statement(element_store(int(0), fresh_object())),
            statement(read),
        ]);
        assert!(destinations(&f).is_empty());
    }

    fn projected(inner: HirExpr, ty: HirType) -> HirExpr {
        expr(
            ty,
            HirExprKind::Field(HirFieldExpr::new(Box::new(inner), 0, TypeId::new(1))),
        )
    }

    /// A scalar field of a slot's object is a copied value, not a second name.
    #[test]
    fn test_element_reclaim_scalar_projection_is_reclaimable() {
        let read = projected(index(local(LocalId::new(0)), int(0), big()), HirType::I64);
        let f = body(vec![
            statement(element_store(int(0), fresh_object())),
            statement(read),
        ]);
        assert!(destinations(&f).contains(&0));
    }

    /// A field that names storage hands out a borrowed view of the object; the
    /// release would dangle it.
    #[test]
    fn test_element_reclaim_storage_projection_disqualifies() {
        let read = projected(
            index(local(LocalId::new(0)), int(0), big()),
            HirType::Array {
                size: ArraySize::Dynamic,
                elem: Box::new(HirType::I32),
            },
        );
        let f = body(vec![
            statement(element_store(int(0), fresh_object())),
            statement(read),
        ]);
        assert!(destinations(&f).is_empty());
    }

    /// A value that is not a fresh unique object — here a read of another
    /// binding — may be an alias, so the store is refused.
    #[test]
    fn test_element_reclaim_alias_value_disqualifies() {
        let f = body(vec![statement(element_store(
            int(0),
            expr(big(), HirExprKind::Local(LocalId::new(9))),
        ))]);
        assert!(destinations(&f).is_empty());
    }

    fn holder(program: &mut HirProgram) -> TypeId {
        program.push_type(HirTypeDef::Class {
            name: "Holder".to_string(),
            base: None,
            traits: Vec::new(),
            fields: vec![HirField {
                name: "cells".to_string(),
                ty: dyn_big(),
                span: sp(),
                visibility: Visibility::Public,
            }],
            methods: Vec::new(),
            type_params: Vec::new(),
            type_args: Vec::new(),
            template_id: None,
            span: sp(),
            facts: Default::default(),
        })
    }

    fn field_receiver(class: TypeId) -> HirExpr {
        expr(
            dyn_big(),
            HirExprKind::Field(HirFieldExpr::new(
                Box::new(expr(HirType::Unit, HirExprKind::SelfExpr)),
                0,
                class,
            )),
        )
    }

    /// `self.cells[i] = new Big()` in statement position.
    fn field_store(class: TypeId) -> HirStmt {
        statement(expr(
            HirType::Unit,
            HirExprKind::Assign(HirAssignExpr {
                target: HirLValue::Index {
                    receiver: Box::new(field_receiver(class)),
                    idx: Box::new(int(0)),
                    idx_signedness: Default::default(),
                    check: Default::default(),
                    len_source: Default::default(),
                    bytes: AccessBytes::default(),
                },
                value: Box::new(fresh_object()),
            }),
        ))
    }

    fn field_buffer_store(class: TypeId) -> HirStmt {
        statement(expr(
            HirType::Unit,
            HirExprKind::Assign(HirAssignExpr {
                target: HirLValue::Field {
                    receiver: Box::new(expr(HirType::Unit, HirExprKind::SelfExpr)),
                    index: 0,
                    origin: class,
                    bytes: AccessBytes::default(),
                },
                value: Box::new(expr(
                    dyn_big(),
                    HirExprKind::NewArray(HirNewArray {
                        elem: big(),
                        count: Box::new(int(8)),
                        strategy: HirAllocStrategy::default(),
                        count_proof: Box::default(),
                        data_init: DataInit::Zeroed,
                        supersedes: None,
                        confinement: FrameConfinement::default(),
                    }),
                )),
            }),
        ))
    }

    fn field_owners(program: &HirProgram) -> FieldElementOwners {
        let ownership = OwnershipFacts::build(program);
        let destructors = HashSet::from([TypeId::new(1)]);
        FieldElementOwners::of(
            ElementProofInputs {
                program,
                ownership: &ownership,
                returns_fresh: &[],
                dispatch: &TraitDispatch::default(),
                clean_move_ins: &CleanMoveIns::of(program, &ownership),
            },
            &destructors,
        )
    }

    fn method_body(stmts: Vec<HirStmt>) -> HirFunction {
        HirFunction {
            name: "Holder::fill".to_string(),
            body: HirBlock::new(stmts, sp()),
            span: sp(),
            ..Default::default()
        }
    }

    /// A field whose buffer is allocated once and whose slots are only written
    /// is the field half of the claim.
    #[test]
    fn test_field_element_owners_buffer_then_stores_is_owned() {
        let mut program = HirProgram::new();
        let class = holder(&mut program);
        program.push_function(method_body(vec![
            field_buffer_store(class),
            field_store(class),
        ]));
        assert!(field_owners(&program).owns_field(class, 0));
    }

    /// An element read anywhere in the program keeps the field out: the object
    /// it names may outlive the store that would release it.
    #[test]
    fn test_field_element_owners_element_read_disqualifies() {
        let mut program = HirProgram::new();
        let class = holder(&mut program);
        program.push_function(method_body(vec![
            field_buffer_store(class),
            field_store(class),
        ]));
        program.push_function(method_body(vec![statement(field_receiver(class))]));
        assert!(!field_owners(&program).owns_field(class, 0));
    }

    /// A buffer whose slots alias each other (`Big[8](v)`) is refused even
    /// though it is an allocation: a release per slot would free one object
    /// eight times.
    #[test]
    fn test_field_element_owners_aliasing_buffer_disqualifies() {
        let mut program = HirProgram::new();
        let class = holder(&mut program);
        let aliasing = statement(expr(
            HirType::Unit,
            HirExprKind::Assign(HirAssignExpr {
                target: HirLValue::Field {
                    receiver: Box::new(expr(HirType::Unit, HirExprKind::SelfExpr)),
                    index: 0,
                    origin: class,
                    bytes: AccessBytes::default(),
                },
                value: Box::new(expr(
                    dyn_big(),
                    HirExprKind::ArrayRepeat {
                        value: Box::new(fresh_object()),
                        count: Box::new(int(8)),
                        fill_elision: FillElision::Written,
                        strategy: HirAllocStrategy::default(),
                        fill_byte: None,
                        headered: true,
                        count_proof: Default::default(),
                        data_init: Default::default(),
                    },
                )),
            }),
        ));
        program.push_function(method_body(vec![aliasing, field_store(class)]));
        assert!(!field_owners(&program).owns_field(class, 0));
    }

    /// A class with a base is refused: an upcast could reach the same physical
    /// field through a key this walk never proved.
    #[test]
    fn test_field_element_owners_derived_class_disqualifies() {
        let mut program = HirProgram::new();
        let base = holder(&mut program);
        let derived = program.push_type(HirTypeDef::Class {
            name: "Derived".to_string(),
            base: Some(base),
            traits: Vec::new(),
            fields: vec![HirField {
                name: "cells".to_string(),
                ty: dyn_big(),
                span: sp(),
                visibility: Visibility::Public,
            }],
            methods: Vec::new(),
            type_params: Vec::new(),
            type_args: Vec::new(),
            template_id: None,
            span: sp(),
            facts: Default::default(),
        });
        program.push_function(method_body(vec![
            field_buffer_store(derived),
            field_store(derived),
        ]));
        assert!(!field_owners(&program).owns_field(derived, 0));
        assert!(
            !field_owners(&program).owns_field(base, 0),
            "a class that is somebody's base is not standalone either"
        );
    }

    /// A local outside the teardown proof's seed set is refused whatever its own
    /// body looks like: the reclaim is a refinement of that proof, never a
    /// substitute for it.
    #[test]
    fn test_local_element_owners_rejects_an_unseeded_local() {
        let f = body(vec![statement(element_store(int(0), fresh_object()))]);
        let program = HirProgram::new();
        let ownership = OwnershipFacts::build(&program);
        let owners = LocalElementOwners::of(
            &f,
            &HashSet::new(),
            &ownership,
            &[],
            &TraitDispatch::default(),
        );
        assert!(!owners.owns(LocalId::new(0)));
    }

    /// The slot count of the fresh inner buffer the fixtures store.
    const ROW_LEN: i128 = 4;

    /// `i32[]`, the buffer one slot of an array of arrays holds.
    fn row() -> HirType {
        HirType::Array {
            size: ArraySize::Dynamic,
            elem: Box::new(HirType::I32),
        }
    }

    /// `new i32[ROW_LEN]`, a fresh inner buffer.
    fn fresh_row() -> HirExpr {
        expr(
            row(),
            HirExprKind::NewArray(HirNewArray {
                elem: HirType::I32,
                count: Box::new(int(ROW_LEN)),
                strategy: HirAllocStrategy::default(),
                count_proof: Box::default(),
                data_init: DataInit::Zeroed,
                supersedes: None,
                confinement: FrameConfinement::default(),
            }),
        )
    }

    /// A fresh inner buffer stored into a slot, then a scalar written and read
    /// through the buffers two slots hold: each use spends the buffer inside one
    /// expression, so the slot keeps its one name.
    #[test]
    fn test_element_reclaim_scalar_through_a_slot_buffer_is_reclaimable() {
        let write = expr(
            HirType::Unit,
            HirExprKind::Assign(HirAssignExpr {
                target: HirLValue::Index {
                    receiver: Box::new(index(local(LocalId::new(0)), int(1), row())),
                    idx: Box::new(int(2)),
                    idx_signedness: Default::default(),
                    check: Default::default(),
                    len_source: Default::default(),
                    bytes: AccessBytes::default(),
                },
                value: Box::new(int(0)),
            }),
        );
        let read = index(
            index(local(LocalId::new(0)), int(0), row()),
            int(1),
            HirType::I32,
        );
        let f = body(vec![
            statement(element_store(int(0), fresh_row())),
            statement(write),
            statement(read),
        ]);
        assert!(destinations(&f).contains(&0));
    }

    /// The slot's buffer read whole is a second name for it.
    #[test]
    fn test_element_reclaim_slot_buffer_read_whole_disqualifies() {
        let read = index(local(LocalId::new(0)), int(0), row());
        let f = body(vec![
            statement(element_store(int(0), fresh_row())),
            statement(read),
        ]);
        assert!(destinations(&f).is_empty());
    }

    /// `drop self.cells[idx]` in statement position.
    fn field_slot_drop(class: TypeId, idx: HirExpr) -> HirStmt {
        let slot = index(field_receiver(class), idx, big());
        HirStmt::new(HirStmtKind::Free(slot), sp())
    }

    /// Whether `Holder.cells` keeps its element release beside `dropped`.
    fn field_owned_beside(dropped: impl FnOnce(TypeId) -> HirStmt) -> bool {
        let mut program = HirProgram::new();
        let class = holder(&mut program);
        program.push_function(method_body(vec![
            field_buffer_store(class),
            field_store(class),
        ]));
        program.push_function(method_body(vec![dropped(class)]));
        field_owners(&program).owns_field(class, 0)
    }

    /// A hand `drop` releases one object and empties its slot: it reads no
    /// element out, so the walk still owes the others theirs.
    #[test]
    fn test_field_element_owners_dropped_slot_keeps_the_field() {
        assert!(field_owned_beside(|class| field_slot_drop(class, int(0))));
        let named = expr(HirType::I64, HirExprKind::Local(LocalId::new(3)));
        assert!(field_owned_beside(|class| field_slot_drop(class, named)));
    }

    /// The slot of a computed index is not emptied after the `drop`, so the walk
    /// would release the object again.
    #[test]
    fn test_field_element_owners_dropped_slot_at_a_computed_index_disqualifies() {
        let computed = index(
            expr(dyn_big(), HirExprKind::Local(LocalId::new(4))),
            int(0),
            HirType::I64,
        );
        assert!(!field_owned_beside(|class| field_slot_drop(
            class, computed
        )));
    }

    #[test]
    fn test_element_reclaim_dropped_slot_is_reclaimable() {
        let slot = index(local(LocalId::new(0)), int(0), big());
        let f = body(vec![
            statement(element_store(int(0), fresh_object())),
            HirStmt::new(HirStmtKind::Free(slot), sp()),
        ]);
        assert!(destinations(&f).contains(&0));
    }
}

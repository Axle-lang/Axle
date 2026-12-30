//! Whole-program eligibility for releasing the value a field store displaces.
//!
//! A field `(origin class, flattened index)` is eligible when the analysis
//! proves — conservatively, leaking on any doubt — that freeing the *old* value
//! at every `receiver.field = V` store can neither double-free nor dangle:
//! (1) its type is a single-owner owned heap slot whose release is a `FreeArray`,
//! a `DropObject`, a `FreeString` or an `EnumPayload` (refcounted `HeapShared` /
//! `HeapWeak` slots are excluded — their balance is `refcount_balance`'s; a
//! `Shared<T>` held *inside* an enum payload is balanced by the constructor's
//! increment and the payload release's decrement); (2) `origin` is a
//! standalone class (no base, no subclass), so the key names one physical field
//! no base/derived view an upcast could alias through; (3) the value is never
//! aliased out anywhere in the program — into a binding, a return, another
//! aggregate / lvalue, or a move call argument; a function that returns the
//! field is an accessor, and the field is aliased out only where a call to it
//! has its result kept ([`AccessorViews`]): past its function, or in a local
//! of a function that can store into the field ([`FieldWriters`]);
//! (4) every store into it moves in
//! a **unique owner** — a fresh allocation, a clean single-owner temp local, or a
//! hand-over call result ([`ReturnedStorage::caller_solely_owns`]) — never a bare
//! alias, a self-reference, or a call whose result the callee may still own.
//!
//! Under 1–4 the field is the sole reference to every value it holds, so
//! `field_store` releases each displaced value and the container's destructor the
//! final one: disjoint, uniquely-owned allocations.
//!
//! A displaced **array** is the one place the proof stops short. It says the
//! buffer is single-owner, not that its slots are: a slot read can move an
//! element into another owned buffer (`bigger[i] = old[i]`), and no pass tracks
//! that move. So the reclaim of an array whose element cleanup would release a
//! moved element keeps its walk only when no slot of the field is read anywhere
//! in the program; otherwise it frees the buffer bare and abandons the elements.
//!
//! That is a leak, and the alternative — releasing an element the new buffer
//! owns — is the double free this gate exists to prevent.
//!
//! `field_store` releases a snapshot of the displaced value *after* the store it
//! guards, so `V` is computed against a live buffer and a `V` that raises leaves
//! the field as it was. Condition 3 is what makes the release safe: a value never
//! aliased out is named by nothing else, so freeing it after the store frees no
//! storage a binding still reads. A viewed field ([`FieldPlan::is_viewed`]) is
//! disqualified wherever a call to its accessor is kept past its function or
//! held by a function that can store into it, and is otherwise read only inside
//! one expression or a local no store can outlive.
//!
//! Widening 3 turns a leak into a use-after-free — the same edge
//! `element_reclaim::movable_source` holds for a slot store, by admitting a
//! bare parameter and nothing else.
//!
//! Built once per program, before any body is rewritten: whether a field is
//! single-owner is asked of the stores the author wrote.

use std::collections::{HashMap, HashSet};

use axle_hir_core::ids::{FunctionId, TypeId};
use axle_hir_core::positions::FieldIndex;
use axle_hir_core::ty::HirType;
use axle_hir_core::verdict::{
    ArrayElementCleanup, ElementOwnership, FieldSlot, HirFunctionKind, LocalRole, SlotOwnership,
};

use axle_hir::program::{HirProgram, HirTypeDef};
use axle_hir::visitor::walk_hir_function;

use axle_sema_facts::ownership::clean_move_ins::CleanMoveIns;
use axle_sema_facts::ownership::provenance::MoveInPremises;
use axle_sema_facts::ownership::retention::OwnershipFacts;
use axle_sema_facts::ownership::sole_use_params::SoleUseParams;
use axle_sema_facts::ownership::strings::OwnedStringProducers;
use axle_sema_ownership::sharing::{Arity, Sharing};

use crate::hir_passes::memory::caller_reach::{CallerReach, FieldWriters};
use crate::hir_passes::memory::drop_insertion::bindings::sole_use_temps::{
    LiteralSources, SoleUseTemps,
};
use crate::hir_passes::memory::drop_insertion::elements::element_reclaim::{
    ElementProofInputs, FieldElementOwners,
};
use crate::hir_passes::memory::drop_insertion::program::callee_returns::{
    CalleeReturns, TraitDispatch,
};
use crate::hir_passes::memory::drop_insertion::program::returns_fresh::ReturnedStorage;
use crate::hir_passes::memory::slot_tables::SlotTables;
use crate::hir_passes::synth_destructors::field_cleanup::{owned_field_cleanup, FieldCleanup};

use super::accessor_views::AccessorViews;
use super::disqualifier::FieldDisqualifier;
use super::whole_values::{StructHolders, WholeValues};

/// The release a displaced value of an eligible field gets — the cleanup the
/// destructor emits for the same field, addressed at the store's own receiver.
pub(super) struct FieldRelease {
    pub(super) ty: HirType,
    pub(super) cleanup: FieldCleanup,
}

/// What [`FieldPlan::build`] reads about the program, every table derived by
/// its caller and none of them here.
#[derive(Clone, Copy)]
pub(in super::super) struct FieldPlanInputs<'a> {
    pub(in super::super) program: &'a HirProgram,
    pub(in super::super) ownership: &'a OwnershipFacts,
    /// What each callee leaves its caller holding.
    pub(in super::super) returns_owned_fresh: &'a [ReturnedStorage],
    pub(in super::super) dispatch: &'a TraitDispatch,
    pub(in super::super) clean_move_ins: &'a CleanMoveIns,
    /// The calls proven to mint their `string`: what a struct literal's temps
    /// are read against, as the release side reads them.
    pub(in super::super) strings: &'a OwnedStringProducers,
}

impl<'a> FieldPlanInputs<'a> {
    /// The share of these inputs the element proof reads.
    fn element_proof(self) -> ElementProofInputs<'a> {
        ElementProofInputs {
            program: self.program,
            ownership: self.ownership,
            returns_fresh: self.returns_owned_fresh,
            dispatch: self.dispatch,
            clean_move_ins: self.clean_move_ins,
        }
    }
}

/// The eligible fields, keyed by `(origin class, flattened field index)` — the
/// [`HirLValue::Field`] / `HirFieldExpr` coordinates.
#[derive(Default)]
pub(in super::super) struct FieldPlan {
    eligible: HashMap<FieldSlot, FieldRelease>,
    /// The fields some function returns bare, eligible or not.
    viewed: HashSet<FieldSlot>,
}

impl FieldPlan {
    /// `true` when some function returns the field, so a call may hand a view
    /// of its buffer.
    pub(super) fn is_viewed(&self, origin: TypeId, index: FieldIndex) -> bool {
        self.viewed.contains(&FieldSlot { origin, index })
    }

    /// The release for a store into `(origin, index)`, or `None` when the field
    /// is not eligible.
    pub(super) fn lookup(&self, origin: TypeId, index: FieldIndex) -> Option<&FieldRelease> {
        self.eligible.get(&FieldSlot { origin, index })
    }

    /// The eligible fields of `class`, by flattened index: the ones a
    /// constructor of it may release itself, each being named by nothing else.
    pub(in super::super) fn sole_fields_of(&self, class: TypeId) -> Vec<FieldIndex> {
        let mut fields: Vec<FieldIndex> = self
            .eligible
            .keys()
            .filter(|slot| slot.origin == class)
            .map(|slot| slot.index)
            .collect();
        fields.sort_unstable();
        fields
    }

    /// The eligible fields whose release is the enum payload teardown.
    pub(in super::super) fn enum_payload_fields(&self) -> HashSet<FieldSlot> {
        self.eligible
            .iter()
            .filter(|(_, release)| release.cleanup.is_enum_payload())
            .map(|(key, _)| *key)
            .collect()
    }

    /// The eligible fields whose release is decided by the field's type and not
    /// by a proof about the program: the object, array and string releases.
    pub(in super::super) fn type_released_fields(&self) -> Vec<FieldSlot> {
        let mut fields: Vec<FieldSlot> = self
            .eligible
            .iter()
            .filter(|(_, release)| !release.cleanup.is_enum_payload())
            .map(|(key, _)| *key)
            .collect();
        fields.sort_unstable();
        fields
    }

    /// Solve eligibility across the whole program: a field some function stores
    /// into, that nothing disqualifies, and whose type a single owner releases.
    pub(in super::super) fn build(inputs: FieldPlanInputs) -> Self {
        let evidence = FieldEvidence::gathered(inputs);
        let releases = FieldReleases::of(inputs.program);

        let mut eligible = HashMap::new();
        // The eligible fields whose release would walk their element slots.
        let mut owned_element_fields: HashSet<FieldSlot> = HashSet::new();
        for &field in &evidence.stored {
            if !evidence.has_one_holder(inputs.program, field) {
                continue;
            }
            let Some(release) = releases.of_field(field) else {
                continue;
            };
            if matches!(&release.cleanup, FieldCleanup::FreeArray(elem) if elem.releases_a_moved_element())
            {
                owned_element_fields.insert(field);
            }
            eligible.insert(field, release);
        }

        let mut plan = FieldPlan {
            eligible,
            viewed: evidence.viewed,
        };
        plan.free_bare_where_elements_moved(inputs, &owned_element_fields);
        plan
    }

    /// Free the buffer only for each owned-element field whose slots may have
    /// moved out, keeping the walk where nothing ever reads them.
    ///
    /// A displaced buffer is released mid-scope, after the grow idiom
    /// `bigger[i] = old[i]` may have moved every slot into the replacement. No
    /// pass tracks a move at element granularity, so walking those slots would
    /// free what the new buffer owns; only a field whose slots nothing reads
    /// proves no move happened.
    ///
    /// Every other field abandons its elements — a leak, never a second
    /// release. A viewed field is one of them: a slot read through the
    /// accessor's result is a read the proof does not see.
    fn free_bare_where_elements_moved(
        &mut self,
        inputs: FieldPlanInputs,
        fields: &HashSet<FieldSlot>,
    ) {
        let never_read = FieldElementOwners::never_read(inputs.element_proof(), fields);
        for &FieldSlot { origin, index } in fields {
            if !self.is_viewed(origin, index) && never_read.owns_field(origin, index) {
                continue;
            }
            if let Some(release) = self.eligible.get_mut(&FieldSlot { origin, index }) {
                release.cleanup = FieldCleanup::FreeArray(ArrayElementCleanup::None);
            }
        }
    }

    /// `self` with `(origin, index)` also returned bare by some function.
    #[cfg(test)]
    pub(super) fn with_accessor_of(mut self, origin: TypeId, index: FieldIndex) -> Self {
        self.viewed.insert(FieldSlot { origin, index });
        self
    }

    /// A plan admitting exactly `(origin, index)`, for a walker test that
    /// needs a field the whole-program solve would have proven.
    #[cfg(test)]
    pub(super) fn admitting(origin: TypeId, index: FieldIndex, release: FieldRelease) -> Self {
        FieldPlan {
            eligible: HashMap::from([(FieldSlot { origin, index }, release)]),
            ..Default::default()
        }
    }
}

/// What the bodies of the program say about its fields: a field disqualified in
/// **any** function stays disqualified, a field stored in **any** function is a
/// candidate.
struct FieldEvidence {
    stored: HashSet<FieldSlot>,
    disqualified: HashSet<FieldSlot>,
    /// The fields some function returns bare.
    viewed: HashSet<FieldSlot>,
    /// One family per struct type: a struct some value of which has a second
    /// holder carries its fields' handles to that holder.
    holders: Sharing<TypeId, FunctionId>,
    /// The classes some class extends.
    base_classes: HashSet<TypeId>,
}

impl FieldEvidence {
    /// Walk every user body once.
    fn gathered(inputs: FieldPlanInputs) -> Self {
        let FieldPlanInputs {
            program,
            ownership,
            returns_owned_fresh,
            dispatch,
            clean_move_ins,
            strings,
        } = inputs;
        let callees = CalleeReturns {
            facts: ownership,
            proven: returns_owned_fresh,
            dispatch,
        };
        let enum_types = program.type_ids_where(|def| matches!(def, HirTypeDef::Enum { .. }));
        let constructors: HashSet<FunctionId> = program
            .iter_user_functions()
            .filter(|f| matches!(f.kind, HirFunctionKind::Constructor { .. }))
            .map(|f| f.id)
            .collect();

        let mut stored = HashSet::new();
        let mut disqualified = HashSet::new();
        let mut holders = StructHolders::new();
        let mut views = AccessorViews::default();
        let mut writers = FieldWriters::over(program.base_class_ids(), constructors);
        for f in program.iter_user_functions() {
            let own_params = SoleUseParams::owned(f);
            let temps = SoleUseTemps::of(f, ownership, strings);
            let mut body = FieldDisqualifier {
                enum_types: &enum_types,
                values: WholeValues::new(program, callees, f, &mut holders),
                callees,
                stored_values: MoveInPremises {
                    clean_temps: clean_move_ins.in_body(f),
                    own_params: own_params.ids(),
                    literals: LiteralSources {
                        temps: &temps,
                        callees,
                    },
                },
                function: f.id,
                body: &f.body,
                release_copies: f.locals_in_role(LocalRole::FieldReleaseCopy),
                disqualified: &mut disqualified,
                stored: &mut stored,
                views: &mut views,
                writers: &mut writers,
                read_in_place: HashSet::new(),
            };
            body.values.enter_body(&f.body);
            walk_hir_function(&mut body, f);
        }

        disqualified.extend(views.disqualified_keys(CallerReach::of(&writers, program)));
        Self {
            stored,
            disqualified,
            viewed: views.viewed(),
            holders: holders.close(),
            base_classes: writers.into_overridable_classes(),
        }
    }

    /// `true` when `field` is the only name of every value it holds: nothing
    /// disqualifies it, no copy of its struct carries its handle away, and no
    /// base or derived view reaches it under another key.
    fn has_one_holder(&self, program: &HirProgram, field: FieldSlot) -> bool {
        let standalone = program.class_base(field.origin).is_none()
            && !self.base_classes.contains(&field.origin);
        standalone
            && !self.disqualified.contains(&field)
            && self.holders.arity(&field.origin) == Arity::Sole
    }
}

/// The release each field's type calls for, read as its destructor reads it.
struct FieldReleases<'a> {
    program: &'a HirProgram,
    destructor_classes: HashSet<TypeId>,
    /// A `Trait[]` field's slots are released by the run-time dispatch the
    /// synthesised destructor emits, so its element type is read against these.
    traits: HashSet<TypeId>,
}

impl<'a> FieldReleases<'a> {
    fn of(program: &'a HirProgram) -> Self {
        Self {
            program,
            destructor_classes: program.destructor_classes(),
            traits: program.type_ids_where(|def| matches!(def, HirTypeDef::Trait { .. })),
        }
    }

    /// What the slots of a field's array hold, under these tables.
    fn slots(&self) -> SlotTables<'_> {
        SlotTables {
            destructors: &self.destructor_classes,
            traits: &self.traits,
            types: &self.program.types,
            handle_classes: &self.program.stdlib_handle_classes,
        }
    }

    /// The release of a value `field` alone holds, `None` when its type owns no
    /// allocation one owner frees.
    ///
    /// What a field owns of its payload is the decision its destructor was
    /// written from: asking the program again here could answer differently.
    fn of_field(&self, field: FieldSlot) -> Option<FieldRelease> {
        let program = self.program;
        let declared = program.type_def(field.origin).declared_fields();
        let ty = declared.get(field.index.index())?.ty.clone();

        let proofs = &program.ownership_proofs;
        let elements = ElementOwnership {
            strings: string_elem_ownership(program, field),
            objects: match proofs.slots_may_be_shared(field) {
                true => SlotOwnership::Borrowed,
                false => SlotOwnership::Owned,
            },
            // No field proof reaches a `T[][]`'s inner buffers.
            buffers: SlotOwnership::Borrowed,
        };
        let cleanup =
            owned_field_cleanup(&ty, self.slots(), elements, proofs.owns_string_field(field))?;
        is_field_single_owner_free(&cleanup).then_some(FieldRelease { ty, cleanup })
    }
}

/// `true` for the field cleanup shapes whose release frees a single-owner
/// allocation outright — the ones safe to run on a displaced value. A
/// refcounted `RefcountDec` / `WeakDec` is excluded: overwriting the slot
/// should decrement, but that coordination is left to `refcount_balance`.
///
/// `FreeString` belongs here for the same reason the other two do, and only
/// because the shape reached it: the field is on the `owned_string_fields`
/// set, which admits a field solely when **every** store into it program-wide
/// writes a fresh producer, a sole-use temp holding one, or a sole-use read of
/// an `own` parameter. `EnumPayload` is admitted on the plan's own proof: the
/// enum value is read by no binding, return or aggregate, and every store moves
/// in a freshly built enum, so the field is the only holder of its payload.
/// `NestedValue` is excluded on the opposite ground: it frees nothing, it runs a
/// teardown over storage laid out inside the object, and that storage is not
/// displaced by a store, it is overwritten by it.
fn is_field_single_owner_free(cleanup: &FieldCleanup) -> bool {
    matches!(
        cleanup,
        FieldCleanup::FreeArray(_)
            | FieldCleanup::DropObject(_)
            | FieldCleanup::FreeString
            | FieldCleanup::EnumPayload(_)
    )
}

/// Whether a `string[]` field owns its elements (stamped at instantiation).
fn string_elem_ownership(program: &HirProgram, field: FieldSlot) -> SlotOwnership {
    match program.owned_string_array_fields.contains(&field) {
        true => SlotOwnership::Owned,
        false => SlotOwnership::Borrowed,
    }
}

#[cfg(test)]
mod tests {
    use axle_common::{Mutability, OwnershipKind};
    use axle_diagnostics::Span;
    use axle_hir_core::ids::{FunctionId, HirNodeId, LocalId, MethodId, ParamId};
    use axle_hir_core::naming::Visibility;
    use axle_hir_core::ops::CastKind;
    use axle_hir_core::positions::TraitMethodIndex;
    use axle_hir_core::ty::{ArraySize, ScalarSignedness};
    use axle_hir_core::verdict::{AccessBytes, HirAllocStrategy, ResultAlias};

    use axle_hir::expr::{
        HirAllocation, HirAssignExpr, HirAwait, HirCallExpr, HirCallTarget, HirCastExpr,
        HirConditional, HirExpr, HirExprKind, HirFieldExpr, HirIndexExpr, HirLValue, HirMatch,
        HirMatchArm, HirNullCoalesce, UnwindEdge,
    };
    use axle_hir::pattern::HirPattern;
    use axle_hir::program::{
        FieldPayloadOwnership, HirField, HirFunction, HirLocal, HirParameter, HirTypeDef,
    };
    use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind, HirVariableDecl};

    use super::*;
    use crate::hir_analyses::ffi_string_ownership::OwnedStringFacts;
    use crate::hir_passes::memory::drop_insertion::program::returns_fresh;
    use crate::hir_passes::synth_destructors::field_payloads;

    fn sp() -> Span {
        Span::new(0, 1)
    }

    fn node() -> HirNodeId {
        HirNodeId::new(0)
    }

    fn dyn_array_ty() -> HirType {
        HirType::Array {
            size: ArraySize::Dynamic,
            elem: Box::new(HirType::I32),
        }
    }

    /// A class with a single owned dynamic-array field `data: i32[]` — its
    /// per-field cleanup is `FreeArray` (single-owner-free), the shape a
    /// displaced value is allowed to be released with.
    fn array_field_class(p: &mut HirProgram, name: &str, base: Option<TypeId>) -> TypeId {
        p.push_type(HirTypeDef::Class {
            name: name.to_string(),
            base,
            traits: Vec::new(),
            fields: vec![HirField {
                name: "data".to_string(),
                ty: dyn_array_ty(),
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

    fn expr(ty: HirType, kind: HirExprKind) -> HirExpr {
        HirExpr::new(node(), sp(), ty, kind)
    }

    /// A fresh, uniquely-owned array allocation — a safe move-in value.
    fn fresh_array() -> HirExpr {
        expr(dyn_array_ty(), HirExprKind::ArrayInit(Vec::new()))
    }

    /// The field store's receiver — a bare `self` parameter.
    fn receiver() -> HirExpr {
        expr(HirType::I32, HirExprKind::Param(ParamId::new(0)))
    }

    /// A whole-field read `self.data` — an alias-out position.
    fn field_read(class: TypeId) -> HirExpr {
        expr(
            dyn_array_ty(),
            HirExprKind::Field(HirFieldExpr::new(
                Box::new(receiver()),
                FieldIndex::new(0),
                class,
            )),
        )
    }

    /// `self.data = <value>;`
    fn store_stmt(class: TypeId, value: HirExpr) -> HirStmt {
        let assign = expr(
            HirType::Unit,
            HirExprKind::Assign(HirAssignExpr {
                target: HirLValue::Field {
                    receiver: Box::new(receiver()),
                    index: FieldIndex::new(0),
                    origin: class,
                    bytes: AccessBytes::default(),
                },
                value: Box::new(value),
            }),
        );
        HirStmt::new(HirStmtKind::Expression(assign), sp())
    }

    fn fn_with_body(name: &str, stmts: Vec<HirStmt>) -> HirFunction {
        HirFunction {
            name: name.to_string(),
            params: vec![HirParameter {
                id: ParamId::new(0),
                name: "self".to_string(),
                ty: HirType::I32,
                ..HirParameter::default()
            }],
            body: HirBlock::new(stmts, sp()),
            span: sp(),
            ..Default::default()
        }
    }

    /// Solve `p` as the pipeline does: a hand-built program has not been
    /// through `synth_destructors`, so the payload decision is stamped here, by the
    /// same decider, unless the test stamped its own.
    fn solve(p: &HirProgram) -> FieldPlan {
        let mut stamped = p.clone();
        if stamped.ownership_proofs.field_payloads.is_none() {
            let decided = field_payloads::decide(p, &OwnedStringFacts::build(p));
            stamped.set_field_payloads(decided);
        }
        let p = &stamped;
        let string_facts = OwnedStringFacts::build(p);
        let ownership = string_facts.ownership();
        let dispatch = TraitDispatch::of(p);
        let fresh = returns_fresh::compute(p, ownership, &dispatch);
        FieldPlan::build(FieldPlanInputs {
            program: p,
            ownership,
            returns_owned_fresh: &fresh,
            dispatch: &dispatch,
            clean_move_ins: &CleanMoveIns::of(p, ownership),
            strings: &OwnedStringProducers::build(p),
        })
    }

    // ── The eligible baseline ───────────────────────────────────────

    #[test]
    fn test_field_plan_fresh_alloc_store_is_eligible() {
        let mut p = HirProgram::new();
        let class = array_field_class(&mut p, "Buffer", None);
        p.push_function(fn_with_body("grow", vec![store_stmt(class, fresh_array())]));
        assert!(
            solve(&p).lookup(class, FieldIndex::new(0)).is_some(),
            "a field only ever overwritten with a fresh unique owner, never aliased out, is eligible"
        );
    }

    #[test]
    fn test_field_plan_clean_temp_move_in_is_eligible() {
        // `let t = <fresh>; self.data = t;` — t is a clean single-owner temp
        // (one fresh-alloc definition, moved once into the field).
        let mut p = HirProgram::new();
        let class = array_field_class(&mut p, "Buffer", None);
        let decl = HirStmt::new(
            HirStmtKind::VariableDecl(HirVariableDecl {
                local: LocalId::new(0),
                name: "t".to_string(),
                ty: dyn_array_ty(),
                init: Some(fresh_array()),
                mutability: Mutability::Mutable,
            }),
            sp(),
        );
        let store = store_stmt(
            class,
            expr(dyn_array_ty(), HirExprKind::Local(LocalId::new(0))),
        );
        p.push_function(fn_with_body("grow", vec![decl, store]));
        assert!(
            solve(&p).lookup(class, FieldIndex::new(0)).is_some(),
            "a clean single-owner temp moved into the field is a safe move-in — eligible"
        );
    }

    /// `fn swapIn(self, <ownership> r: i32[]) { self.data = r; }`
    fn store_of_a_parameter(p: &mut HirProgram, class: TypeId, ownership: OwnershipKind) {
        let mut f = fn_with_body(
            "swapIn",
            vec![store_stmt(
                class,
                expr(dyn_array_ty(), HirExprKind::Param(ParamId::new(1))),
            )],
        );
        f.params.push(HirParameter {
            id: ParamId::new(1),
            name: "r".to_string(),
            ty: dyn_array_ty(),
            ownership,
            ..HirParameter::default()
        });
        p.push_function(f);
    }

    #[test]
    fn test_field_plan_own_parameter_move_in_is_eligible() {
        let mut p = HirProgram::new();
        let class = array_field_class(&mut p, "Buffer", None);
        store_of_a_parameter(&mut p, class, OwnershipKind::Owned);
        assert!(
            solve(&p).lookup(class, FieldIndex::new(0)).is_some(),
            "the caller hands an `own` parameter over, so storing it moves in a unique owner"
        );
    }

    #[test]
    fn test_field_plan_own_parameter_stored_twice_disqualifies() {
        let mut p = HirProgram::new();
        let class = array_field_class(&mut p, "Buffer", None);
        let param = || expr(dyn_array_ty(), HirExprKind::Param(ParamId::new(1)));
        let mut f = fn_with_body(
            "twice",
            vec![store_stmt(class, param()), store_stmt(class, param())],
        );
        f.params.push(HirParameter {
            id: ParamId::new(1),
            name: "r".to_string(),
            ty: dyn_array_ty(),
            ownership: OwnershipKind::Owned,
            ..HirParameter::default()
        });
        p.push_function(f);
        assert!(
            solve(&p).lookup(class, FieldIndex::new(0)).is_none(),
            "one buffer stored into two places has two holders"
        );
    }

    #[test]
    fn test_field_plan_borrowed_parameter_move_in_disqualifies() {
        let mut p = HirProgram::new();
        let class = array_field_class(&mut p, "Buffer", None);
        store_of_a_parameter(&mut p, class, OwnershipKind::Borrowed);
        assert!(
            solve(&p).lookup(class, FieldIndex::new(0)).is_none(),
            "a borrowed parameter's storage stays the caller's: releasing the displaced value is unproven"
        );
    }

    // ── The conservative-to-leak boundary (every doubt ⇒ NOT eligible) ─

    #[test]
    fn test_field_plan_alias_out_into_let_disqualifies() {
        // Monotone union: eligible-looking in `grow`, aliased out in `peek`,
        // whose view the store after it may outlive; disqualified in ANY
        // function stays disqualified program-wide.
        let mut p = HirProgram::new();
        let class = array_field_class(&mut p, "Buffer", None);
        p.push_function(fn_with_body("grow", vec![store_stmt(class, fresh_array())]));
        let alias = HirStmt::new(
            HirStmtKind::VariableDecl(HirVariableDecl {
                local: LocalId::new(0),
                name: "b".to_string(),
                ty: dyn_array_ty(),
                init: Some(field_read(class)),
                mutability: Mutability::Mutable,
            }),
            sp(),
        );
        let replace = store_stmt(class, fresh_array());
        p.push_function(fn_with_body("peek", vec![alias, replace]));
        assert!(
            solve(&p).lookup(class, FieldIndex::new(0)).is_none(),
            "a field aliased out anywhere in the program stays disqualified (leak is safe, dangle is not)"
        );
    }

    /// `let <name> = self.data;` then a store into the field, in a function of
    /// its own beside a `grow` that stores a fresh array: whether the field
    /// keeps its release. The local is named `name` and plays `role`; read as
    /// a view, the store may run under it.
    fn field_survives_copy_named(name: &str, role: LocalRole) -> bool {
        let mut p = HirProgram::new();
        let class = array_field_class(&mut p, "Buffer", None);
        p.push_function(fn_with_body("grow", vec![store_stmt(class, fresh_array())]));
        let copy = HirStmt::new(
            HirStmtKind::VariableDecl(HirVariableDecl {
                local: LocalId::new(0),
                name: name.to_string(),
                ty: dyn_array_ty(),
                init: Some(field_read(class)),
                mutability: Mutability::Immutable,
            }),
            sp(),
        );
        let replace = store_stmt(class, fresh_array());
        let mut teardown = fn_with_body("teardown", vec![copy, replace]);
        let mut local = HirLocal {
            id: LocalId::new(0),
            name: name.to_string(),
            ty: dyn_array_ty(),
            span: sp(),
            ..HirLocal::default()
        };
        local.set_role(role);
        teardown.locals.push(local);
        p.push_function(teardown);
        solve(&p).lookup(class, FieldIndex::new(0)).is_some()
    }

    /// The copy a destructor binds to release an enum field is the release
    /// itself, so it does not count as a second holder; a copy the author wrote
    /// does, whatever it is named.
    #[test]
    fn test_field_plan_release_copy_does_not_disqualify_but_a_written_copy_does() {
        assert!(field_survives_copy_named(
            "copy",
            LocalRole::FieldReleaseCopy
        ));
        assert!(!field_survives_copy_named("copy", LocalRole::Binding));
    }

    /// The role is the property; the spelling proves nothing.
    #[test]
    fn test_field_plan_a_local_spelled_like_a_release_copy_still_disqualifies() {
        let spelled = axle_hir_core::naming::field_release_temp(LocalId::new(0));
        assert!(!field_survives_copy_named(&spelled, LocalRole::Binding));
    }

    /// A struct `Holder { data : i32[] }`, a value type: its field is keyed
    /// `(Holder, 0)`.
    fn array_field_struct(p: &mut HirProgram) -> TypeId {
        p.push_type(HirTypeDef::Struct {
            name: "Holder".to_string(),
            fields: vec![HirField {
                name: "data".to_string(),
                ty: dyn_array_ty(),
                span: sp(),
                visibility: Visibility::Public,
            }],
            traits: Vec::new(),
            methods: Vec::new(),
            type_params: Vec::new(),
            type_args: Vec::new(),
            template_id: None,
            span: sp(),
        })
    }

    #[test]
    fn test_field_plan_whole_struct_copy_disqualifies_its_owned_fields() {
        // `var b = a;` copies the handle `a.data` holds, so the store
        // `b.data = <fresh>` would free a buffer `a` still names. The copy reads
        // the struct, not a `Field`, so the field-read test alone misses it.
        let mut p = HirProgram::new();
        let holder = array_field_struct(&mut p);
        p.push_function(fn_with_body(
            "grow",
            vec![store_stmt(holder, fresh_array())],
        ));
        let copy = HirStmt::new(
            HirStmtKind::VariableDecl(HirVariableDecl {
                local: LocalId::new(1),
                name: "b".to_string(),
                ty: HirType::User(holder),
                init: Some(expr(
                    HirType::User(holder),
                    HirExprKind::Local(LocalId::new(0)),
                )),
                mutability: Mutability::Mutable,
            }),
            sp(),
        );
        p.push_function(fn_with_body("duplicate", vec![copy]));
        assert!(
            solve(&p).lookup(holder, FieldIndex::new(0)).is_none(),
            "a field of a struct copied whole is aliased: freeing its displaced value dangles the source"
        );
    }

    #[test]
    fn test_field_plan_struct_never_copied_stays_eligible() {
        let mut p = HirProgram::new();
        let holder = array_field_struct(&mut p);
        p.push_function(fn_with_body(
            "grow",
            vec![store_stmt(holder, fresh_array())],
        ));
        assert!(
            solve(&p).lookup(holder, FieldIndex::new(0)).is_some(),
            "no whole-struct copy anywhere: the field keeps its release"
        );
    }

    /// The function id `expose` receives: `grow` is pushed first.
    const EXPOSE: FunctionId = FunctionId::new(1);

    /// A call to the accessor `expose`, typed as the field it returns.
    fn accessor_call() -> HirExpr {
        expr(
            dyn_array_ty(),
            HirExprKind::Call(HirCallExpr {
                target: HirCallTarget::Function(EXPOSE),
                args: Vec::new(),
                callee_span: sp(),
                effect: Default::default(),
            }),
        )
    }

    /// `fn expose() { return self.data; }` pushed after `grow`.
    fn push_accessor(p: &mut HirProgram, class: TypeId) {
        p.push_function(fn_with_body("grow", vec![store_stmt(class, fresh_array())]));
        let ret = HirStmt::new(HirStmtKind::Return(Some(field_read(class))), sp());
        p.push_function(fn_with_body("expose", vec![ret]));
    }

    fn statement(e: HirExpr) -> HirStmt {
        HirStmt::new(HirStmtKind::Expression(e), sp())
    }

    fn bind_stmt(init: HirExpr) -> HirStmt {
        HirStmt::new(
            HirStmtKind::VariableDecl(HirVariableDecl {
                local: LocalId::new(0),
                name: "v".to_string(),
                ty: dyn_array_ty(),
                init: Some(init),
                mutability: Mutability::Mutable,
            }),
            sp(),
        )
    }

    /// `expose()[0]` — a slot read, the view dies inside the expression.
    fn accessor_slot_read() -> HirExpr {
        expr(
            HirType::I32,
            HirExprKind::Index(HirIndexExpr {
                receiver: Box::new(accessor_call()),
                idx: Box::new(expr(HirType::I32, HirExprKind::IntLiteral(0))),
                idx_signedness: Default::default(),
                check: Default::default(),
                len_source: Default::default(),
                bytes: AccessBytes::default(),
            }),
        )
    }

    fn assert_bound_view_disqualifies(user: Vec<HirStmt>, why: &str) {
        let mut p = HirProgram::new();
        let class = array_field_class(&mut p, "Buffer", None);
        push_accessor(&mut p, class);
        p.push_function(fn_with_body("user", user));
        assert!(
            solve(&p).lookup(class, FieldIndex::new(0)).is_none(),
            "{why}"
        );
    }

    /// Whether `Buffer.data` keeps its release when `user` runs beside the
    /// accessor `expose` and the writer `grow`.
    fn field_survives_user(user: impl FnOnce(TypeId) -> Vec<HirStmt>) -> bool {
        let mut p = HirProgram::new();
        let class = array_field_class(&mut p, "Buffer", None);
        push_accessor(&mut p, class);
        p.push_function(fn_with_body("user", user(class)));
        solve(&p).lookup(class, FieldIndex::new(0)).is_some()
    }

    /// The function id `grow`, the writer of the field, receives.
    const GROW: u32 = 0;

    /// A call that returns nothing, to the function `function`.
    fn unit_call(function: u32) -> HirExpr {
        expr(
            HirType::Unit,
            HirExprKind::Call(HirCallExpr {
                target: HirCallTarget::Function(FunctionId::new(function)),
                args: Vec::new(),
                callee_span: sp(),
                effect: Default::default(),
            }),
        )
    }

    /// `v[0]`, the view `bind_stmt` holds read in place.
    fn held_view_slot_read() -> HirExpr {
        expr(
            HirType::I32,
            HirExprKind::Index(HirIndexExpr {
                receiver: Box::new(expr(dyn_array_ty(), HirExprKind::Local(LocalId::new(0)))),
                idx: Box::new(expr(HirType::I32, HirExprKind::IntLiteral(0))),
                idx_signedness: Default::default(),
                check: Default::default(),
                len_source: Default::default(),
                bytes: AccessBytes::default(),
            }),
        )
    }

    /// `let v = expose(); <statements>` — the shape a function that binds the
    /// accessor's view and goes on to do something.
    fn bind_then(rest: Vec<HirStmt>) -> Vec<HirStmt> {
        let mut user = vec![bind_stmt(accessor_call())];
        user.extend(rest);
        user
    }

    #[test]
    fn test_field_plan_accessor_used_in_expression_stays_eligible() {
        let mut p = HirProgram::new();
        let class = array_field_class(&mut p, "Buffer", None);
        push_accessor(&mut p, class);
        p.push_function(fn_with_body("user", vec![statement(accessor_slot_read())]));
        let plan = solve(&p);
        assert!(
            plan.lookup(class, FieldIndex::new(0)).is_some(),
            "a view that dies inside its expression does not alias the field"
        );
        assert!(
            plan.is_viewed(class, FieldIndex::new(0)),
            "the accessor is recorded"
        );
    }

    #[test]
    fn test_field_plan_accessor_body_tail_alone_stays_eligible() {
        let mut p = HirProgram::new();
        let class = array_field_class(&mut p, "Buffer", None);
        p.push_function(fn_with_body("grow", vec![store_stmt(class, fresh_array())]));
        let mut tail = fn_with_body("expose", Vec::new());
        tail.body.result = Some(Box::new(field_read(class)));
        p.push_function(tail);
        assert!(
            solve(&p).lookup(class, FieldIndex::new(0)).is_some(),
            "the function body's own tail is an accessor return, not an escape"
        );
    }

    #[test]
    fn test_field_plan_field_tail_of_nested_block_disqualifies() {
        let mut p = HirProgram::new();
        let class = array_field_class(&mut p, "Buffer", None);
        p.push_function(fn_with_body("grow", vec![store_stmt(class, fresh_array())]));
        let mut inner = HirBlock::new(Vec::new(), sp());
        inner.result = Some(Box::new(field_read(class)));
        let mut user = fn_with_body("user", Vec::new());
        user.body.result = Some(Box::new(expr(
            dyn_array_ty(),
            HirExprKind::Block(Box::new(inner)),
        )));
        p.push_function(user);
        assert!(
            solve(&p).lookup(class, FieldIndex::new(0)).is_none(),
            "a block result other than the body's own flows somewhere unknown"
        );
    }

    #[test]
    fn test_field_plan_held_accessor_view_with_no_reachable_store_stays_eligible() {
        assert!(
            field_survives_user(|_| bind_then(Vec::new())),
            "a view only the binding function holds, in a function that stores nothing, outlives no release"
        );
        assert!(
            field_survives_user(|_| bind_then(vec![statement(held_view_slot_read())])),
            "reading the held array in place keeps the view inside the function"
        );
    }

    #[test]
    fn test_field_plan_held_accessor_view_with_a_store_in_the_function_disqualifies() {
        assert!(
            !field_survives_user(|class| bind_then(vec![store_stmt(class, fresh_array())])),
            "a store of the field while the view lives frees the buffer the view reads"
        );
    }

    #[test]
    fn test_field_plan_held_accessor_view_with_a_call_that_stores_disqualifies() {
        assert!(
            !field_survives_user(|_| bind_then(vec![statement(unit_call(GROW))])),
            "a callee that stores the field frees the buffer under the held view"
        );
    }

    #[test]
    fn test_field_plan_held_accessor_view_with_a_call_that_reaches_a_store_disqualifies() {
        // `user` binds, then calls `helper`, which calls `grow`.
        let mut p = HirProgram::new();
        let class = array_field_class(&mut p, "Buffer", None);
        push_accessor(&mut p, class);
        const HELPER: u32 = 3;
        p.push_function(fn_with_body(
            "user",
            bind_then(vec![statement(unit_call(HELPER))]),
        ));
        p.push_function(fn_with_body("helper", vec![statement(unit_call(GROW))]));
        assert!(
            solve(&p).lookup(class, FieldIndex::new(0)).is_none(),
            "the writer is reached through a callee of a callee"
        );
    }

    #[test]
    fn test_field_plan_held_accessor_view_with_a_call_to_a_reader_stays_eligible() {
        // `user` binds, then calls `helper`, which only reads.
        let mut p = HirProgram::new();
        let class = array_field_class(&mut p, "Buffer", None);
        push_accessor(&mut p, class);
        const HELPER: u32 = 3;
        p.push_function(fn_with_body(
            "user",
            bind_then(vec![statement(unit_call(HELPER))]),
        ));
        p.push_function(fn_with_body("helper", Vec::new()));
        assert!(
            solve(&p).lookup(class, FieldIndex::new(0)).is_some(),
            "a callee that reaches no store cannot free the buffer"
        );
    }

    #[test]
    fn test_field_plan_held_accessor_view_with_an_unnamed_call_disqualifies() {
        let trait_call = expr(
            HirType::Unit,
            HirExprKind::Call(HirCallExpr {
                target: HirCallTarget::TraitMethod {
                    trait_id: TypeId::new(5),
                    method_index: TraitMethodIndex::new(0),
                },
                args: Vec::new(),
                callee_span: sp(),
                effect: Default::default(),
            }),
        );
        assert!(
            !field_survives_user(|_| bind_then(vec![statement(trait_call)])),
            "a call no body can be named for may store anything"
        );
    }

    #[test]
    fn test_field_plan_held_accessor_view_across_a_suspension_disqualifies() {
        let suspend = expr(
            HirType::Unit,
            HirExprKind::Await(HirAwait {
                future: Box::new(expr(HirType::I32, HirExprKind::IntLiteral(0))),
                unwind: UnwindEdge::default(),
            }),
        );
        assert!(
            !field_survives_user(|_| bind_then(vec![statement(suspend)])),
            "another task may store the field while this one is suspended"
        );
    }

    #[test]
    fn test_field_plan_held_accessor_view_returned_through_its_local_disqualifies() {
        assert_bound_view_disqualifies(
            bind_then(vec![HirStmt::new(
                HirStmtKind::Return(Some(expr(
                    dyn_array_ty(),
                    HirExprKind::Local(LocalId::new(0)),
                ))),
                sp(),
            )]),
            "a view returned through its local reaches a caller this analysis cannot bound",
        );
    }

    #[test]
    fn test_field_plan_held_accessor_view_copied_into_another_local_disqualifies() {
        let copy = HirStmt::new(
            HirStmtKind::VariableDecl(HirVariableDecl {
                local: LocalId::new(1),
                name: "w".to_string(),
                ty: dyn_array_ty(),
                init: Some(expr(dyn_array_ty(), HirExprKind::Local(LocalId::new(0)))),
                mutability: Mutability::Immutable,
            }),
            sp(),
        );
        assert_bound_view_disqualifies(
            bind_then(vec![copy]),
            "a second name for the view is a read the analysis does not follow",
        );
    }

    #[test]
    fn test_field_plan_accessor_view_assigned_to_a_field_disqualifies() {
        let mut p = HirProgram::new();
        let class = array_field_class(&mut p, "Buffer", None);
        let sink = array_field_class(&mut p, "Sink", None);
        push_accessor(&mut p, class);
        p.push_function(fn_with_body(
            "user",
            vec![store_stmt(sink, accessor_call())],
        ));
        assert!(
            solve(&p).lookup(class, FieldIndex::new(0)).is_none(),
            "a view stored into another place outlives the expression"
        );
    }

    #[test]
    fn test_field_plan_returned_accessor_view_disqualifies() {
        assert_bound_view_disqualifies(
            vec![HirStmt::new(
                HirStmtKind::Return(Some(accessor_call())),
                sp(),
            )],
            "a view returned onward reaches a caller this analysis cannot bound",
        );
    }

    #[test]
    fn test_field_plan_accessor_view_passed_to_retaining_callee_disqualifies() {
        let mut p = HirProgram::new();
        let class = array_field_class(&mut p, "Buffer", None);
        let sink = array_field_class(&mut p, "Sink", None);
        push_accessor(&mut p, class);
        let keep = expr(
            HirType::Unit,
            HirExprKind::Call(HirCallExpr {
                target: HirCallTarget::Method {
                    class: sink,
                    method: MethodId::new(0),
                },
                args: vec![accessor_call()],
                callee_span: sp(),
                effect: Default::default(),
            }),
        );
        p.push_function(fn_with_body("user", vec![statement(keep)]));
        assert!(
            solve(&p).lookup(class, FieldIndex::new(0)).is_none(),
            "a callee that may keep its argument keeps the view"
        );
    }

    #[test]
    fn test_field_plan_accessor_view_carried_by_a_callee_result_disqualifies() {
        // `pass(expose());` — the callee may hand its argument back.
        let pass = expr(
            dyn_array_ty(),
            HirExprKind::Call(HirCallExpr {
                target: HirCallTarget::Function(FunctionId::new(7)),
                args: vec![accessor_call()],
                callee_span: sp(),
                effect: Default::default(),
            }),
        );
        assert_bound_view_disqualifies(
            vec![statement(pass)],
            "a call result that names storage may be the view it was passed",
        );
    }

    #[test]
    fn test_field_plan_unnamed_bound_callee_disqualifies_every_viewed_field() {
        // `let v = <trait call>` — dispatch may reach any accessor.
        let unnamed = expr(
            dyn_array_ty(),
            HirExprKind::Call(HirCallExpr {
                target: HirCallTarget::TraitMethod {
                    trait_id: TypeId::new(5),
                    method_index: TraitMethodIndex::new(0),
                },
                args: Vec::new(),
                callee_span: sp(),
                effect: Default::default(),
            }),
        );
        assert_bound_view_disqualifies(
            vec![bind_stmt(unnamed)],
            "a bound call no body can be named for may return any viewed field",
        );
    }

    #[test]
    fn test_field_plan_opaque_call_rhs_disqualifies() {
        // `self.data = make()` — a call result is not a provably-fresh unique
        // owner, so the store is not a safe move-in.
        let mut p = HirProgram::new();
        let class = array_field_class(&mut p, "Buffer", None);
        let call = expr(
            dyn_array_ty(),
            HirExprKind::Call(HirCallExpr {
                target: HirCallTarget::Function(FunctionId::new(9)),
                args: Vec::new(),
                callee_span: sp(),
                effect: Default::default(),
            }),
        );
        p.push_function(fn_with_body("grow", vec![store_stmt(class, call)]));
        assert!(
            solve(&p).lookup(class, FieldIndex::new(0)).is_none(),
            "a store whose value is an opaque call is not a unique-owner move-in"
        );
    }

    #[test]
    fn test_field_plan_field_passed_as_moved_arg_disqualifies() {
        // `sink.m(self.data)` — a method arg may retain the buffer
        // (`retains_arg` is conservatively true for a method target).
        let mut p = HirProgram::new();
        let class = array_field_class(&mut p, "Buffer", None);
        let sink = array_field_class(&mut p, "Sink", None);
        p.push_function(fn_with_body("grow", vec![store_stmt(class, fresh_array())]));
        let call = expr(
            HirType::Unit,
            HirExprKind::Call(HirCallExpr {
                target: HirCallTarget::Method {
                    class: sink,
                    method: MethodId::new(0),
                },
                args: vec![field_read(class)],
                callee_span: sp(),
                effect: Default::default(),
            }),
        );
        p.push_function(fn_with_body(
            "leak",
            vec![HirStmt::new(HirStmtKind::Expression(call), sp())],
        ));
        assert!(
            solve(&p).lookup(class, FieldIndex::new(0)).is_none(),
            "the field moved into a method argument may be retained — not eligible"
        );
    }

    #[test]
    fn test_field_plan_field_into_ctor_alloc_disqualifies() {
        // `new Wrapper(self.data)` — the constructed object may retain the
        // buffer (`allocation_args` treats every ctor arg as aliasing).
        let mut p = HirProgram::new();
        let class = array_field_class(&mut p, "Buffer", None);
        let wrapper = array_field_class(&mut p, "Wrapper", None);
        p.push_function(fn_with_body("grow", vec![store_stmt(class, fresh_array())]));
        let alloc = expr(
            HirType::heap_owned_class(wrapper),
            HirExprKind::HeapAlloc(HirAllocation {
                escape: Default::default(),
                ctor: Default::default(),
                ctor_fid: None,
                ty: wrapper,
                args: vec![field_read(class)],
                strategy: HirAllocStrategy::LibcUnzeroed,
                unwind: Default::default(),
            }),
        );
        p.push_function(fn_with_body(
            "wrap",
            vec![HirStmt::new(HirStmtKind::Expression(alloc), sp())],
        ));
        assert!(
            solve(&p).lookup(class, FieldIndex::new(0)).is_none(),
            "a field moved into a constructor argument is retained — not eligible"
        );
    }

    // ── Structural gates (standalone keying, single-owner-free) ──────

    #[test]
    fn test_field_plan_subclass_field_not_standalone() {
        // A class WITH a base keys a field an upcast could alias through the
        // base view — never standalone-eligible (base/subclass keying).
        let mut p = HirProgram::new();
        let base = array_field_class(&mut p, "Base", None);
        let derived = array_field_class(&mut p, "Derived", Some(base));
        p.push_function(fn_with_body(
            "grow",
            vec![store_stmt(derived, fresh_array())],
        ));
        assert!(
            solve(&p).lookup(derived, FieldIndex::new(0)).is_none(),
            "a derived class's field is not standalone"
        );
    }

    #[test]
    fn test_field_plan_base_class_field_not_standalone() {
        // A class that IS someone's base is likewise not standalone.
        let mut p = HirProgram::new();
        let base = array_field_class(&mut p, "Base", None);
        let _derived = array_field_class(&mut p, "Derived", Some(base));
        p.push_function(fn_with_body("grow", vec![store_stmt(base, fresh_array())]));
        assert!(
            solve(&p).lookup(base, FieldIndex::new(0)).is_none(),
            "a class that is a base is not standalone — a derived view could alias the field"
        );
    }

    #[test]
    fn test_field_plan_refcounted_field_not_single_owner_free() {
        // A `Shared<T>` field's cleanup is `RefcountDec`, whose balance
        // belongs to `refcount_balance`, not the single-owner release. The
        // store's value is a fresh alloc (a safe move-in), so ONLY the
        // cleanup-shape gate can reject it.
        let mut p = HirProgram::new();
        let class = p.push_type(HirTypeDef::Class {
            name: "Node".to_string(),
            base: None,
            traits: Vec::new(),
            fields: vec![HirField {
                name: "next".to_string(),
                ty: HirType::HeapShared(Box::new(HirType::I32)),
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
        let fresh = expr(
            HirType::heap_owned_class(class),
            HirExprKind::HeapAlloc(HirAllocation {
                escape: Default::default(),
                ctor: Default::default(),
                ctor_fid: None,
                ty: class,
                args: Vec::new(),
                strategy: HirAllocStrategy::LibcUnzeroed,
                unwind: Default::default(),
            }),
        );
        p.push_function(fn_with_body("set", vec![store_stmt(class, fresh)]));
        assert!(
            solve(&p).lookup(class, FieldIndex::new(0)).is_none(),
            "a refcounted field is excluded — its balance is refcount_balance's"
        );
    }

    fn string_array_ty() -> HirType {
        HirType::Array {
            size: ArraySize::Dynamic,
            elem: Box::new(HirType::String),
        }
    }

    /// A standalone class whose one field is an element-owning `string[]` —
    /// the shape a monomorphised `T[] → string[]` field carries.
    fn string_array_field_class(p: &mut HirProgram, name: &str) -> TypeId {
        let class = p.push_type(HirTypeDef::Class {
            name: name.to_string(),
            base: None,
            traits: Vec::new(),
            fields: vec![HirField {
                name: "items".to_string(),
                ty: string_array_ty(),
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
        p.owned_string_array_fields.insert(FieldSlot {
            origin: class,
            index: FieldIndex::new(0),
        });
        class
    }

    fn fresh_string_array() -> HirExpr {
        expr(string_array_ty(), HirExprKind::ArrayInit(Vec::new()))
    }

    fn string_field_read(class: TypeId) -> HirExpr {
        expr(
            string_array_ty(),
            HirExprKind::Field(HirFieldExpr::new(
                Box::new(receiver()),
                FieldIndex::new(0),
                class,
            )),
        )
    }

    /// `let k : string = self.items[0];` — a slot read, which may have moved an
    /// element out of the field's buffer.
    fn element_read_decl(class: TypeId) -> HirStmt {
        let read = expr(
            HirType::String,
            HirExprKind::Index(HirIndexExpr {
                receiver: Box::new(string_field_read(class)),
                idx: Box::new(expr(HirType::I32, HirExprKind::IntLiteral(0))),
                idx_signedness: Default::default(),
                check: Default::default(),
                len_source: Default::default(),
                bytes: AccessBytes::default(),
            }),
        );
        HirStmt::new(
            HirStmtKind::VariableDecl(HirVariableDecl {
                local: LocalId::new(9),
                name: "k".to_string(),
                ty: HirType::String,
                init: Some(read),
                mutability: Mutability::Immutable,
            }),
            sp(),
        )
    }

    /// A displaced buffer whose slots the program reads may have had its
    /// elements moved into the buffer that replaces it, so the reclaim frees the
    /// buffer and abandons the elements.
    #[test]
    fn test_field_plan_displaced_string_buffer_read_slots_frees_the_buffer_only() {
        let mut p = HirProgram::new();
        let class = string_array_field_class(&mut p, "Bag");
        p.push_function(fn_with_body(
            "grow",
            vec![
                store_stmt(class, fresh_string_array()),
                element_read_decl(class),
                store_stmt(class, fresh_string_array()),
            ],
        ));
        let plan = solve(&p);
        let release = plan
            .lookup(class, FieldIndex::new(0))
            .expect("the field is still single-owner: only its elements moved");
        match &release.cleanup {
            FieldCleanup::FreeArray(ArrayElementCleanup::None) => {}
            other => panic!("a read slot may have moved out; expected a bare free, got {other:?}"),
        }
    }

    /// A field whose slots nothing reads cannot have moved an element out, so
    /// the reclaim keeps the element walk it has always had.
    #[test]
    fn test_field_plan_displaced_string_buffer_unread_slots_keeps_the_walk() {
        let mut p = HirProgram::new();
        let class = string_array_field_class(&mut p, "Bag");
        p.push_function(fn_with_body(
            "replace",
            vec![
                store_stmt(class, fresh_string_array()),
                store_stmt(class, fresh_string_array()),
            ],
        ));
        let plan = solve(&p);
        let release = plan
            .lookup(class, FieldIndex::new(0))
            .expect("the field is eligible");
        match &release.cleanup {
            FieldCleanup::FreeArray(ArrayElementCleanup::FreeString) => {}
            other => panic!("no slot is read, so the walk stays; got {other:?}"),
        }
    }

    // ── Value flow through branches and casts ───────────────────────

    /// `<flag> ? then_expr : else_expr`
    fn choose(then_expr: HirExpr, else_expr: HirExpr) -> HirExpr {
        let ty = then_expr.ty.clone();
        expr(
            ty,
            HirExprKind::Ternary(HirConditional {
                cond: Box::new(expr(HirType::Bool, HirExprKind::BoolLiteral(true))),
                then_expr: Box::new(then_expr),
                else_expr: Box::new(else_expr),
            }),
        )
    }

    /// `<inner> as <the same type, nullable>`: the widening a nullable slot's
    /// initialiser carries.
    fn widened(inner: HirExpr) -> HirExpr {
        let to = HirType::Nullable(Box::new(inner.ty.clone()));
        expr(
            to.clone(),
            HirExprKind::Cast(HirCastExpr {
                expr: Box::new(inner),
                to,
                kind: CastKind::NullableWrap,
                signedness: ScalarSignedness::Signed,
                narrowing_fit: Default::default(),
            }),
        )
    }

    /// `let v = <value>;` then a store of a fresh array into `Buffer.data`, in
    /// a function beside a `grow` that stores one too: whether that field keeps
    /// its release. A view of the field `v` holds is outlived by the store.
    fn field_survives_binding(value: impl FnOnce(TypeId) -> HirExpr) -> bool {
        let mut p = HirProgram::new();
        let class = array_field_class(&mut p, "Buffer", None);
        p.push_function(fn_with_body("grow", vec![store_stmt(class, fresh_array())]));
        let replace = store_stmt(class, fresh_array());
        p.push_function(fn_with_body("user", vec![bind_stmt(value(class)), replace]));
        solve(&p).lookup(class, FieldIndex::new(0)).is_some()
    }

    /// `let v = self.data;` that nothing reads and nothing stores under: the
    /// view cannot outlive the buffer, so the field keeps its release.
    #[test]
    fn test_field_plan_unread_let_view_keeps_the_field() {
        let mut p = HirProgram::new();
        let class = array_field_class(&mut p, "Buffer", None);
        p.push_function(fn_with_body("grow", vec![store_stmt(class, fresh_array())]));
        p.push_function(fn_with_body("user", vec![bind_stmt(field_read(class))]));
        assert!(solve(&p).lookup(class, FieldIndex::new(0)).is_some());
    }

    #[test]
    fn test_field_plan_alias_out_through_a_ternary_branch_disqualifies() {
        assert!(
            !field_survives_binding(|class| choose(field_read(class), fresh_array())),
            "`let b = c ? self.data : x` names the buffer under another binding"
        );
        assert!(
            !field_survives_binding(|class| choose(fresh_array(), field_read(class))),
            "the else branch carries the field as surely as the then branch"
        );
    }

    #[test]
    fn test_field_plan_alias_out_through_a_cast_around_a_branch_disqualifies() {
        assert!(!field_survives_binding(|class| widened(choose(
            widened(field_read(class)),
            fresh_array()
        ))));
    }

    #[test]
    fn test_field_plan_alias_out_through_a_null_coalesce_disqualifies() {
        assert!(!field_survives_binding(|class| {
            expr(
                dyn_array_ty(),
                HirExprKind::NullCoalesce(HirNullCoalesce {
                    lhs: Box::new(fresh_array()),
                    rhs: Box::new(field_read(class)),
                    branchless: false,
                }),
            )
        }));
    }

    #[test]
    fn test_field_plan_alias_out_through_a_match_arm_disqualifies() {
        assert!(!field_survives_binding(|class| {
            let arm = |body: HirExpr| HirMatchArm {
                pattern: HirPattern::Wildcard,
                guard: None,
                body,
                span: sp(),
            };
            expr(
                dyn_array_ty(),
                HirExprKind::Match(HirMatch {
                    scrutinee: Box::new(expr(HirType::I32, HirExprKind::IntLiteral(0))),
                    arms: vec![arm(fresh_array()), arm(field_read(class))],
                }),
            )
        }));
    }

    #[test]
    fn test_field_plan_a_branch_without_the_field_keeps_the_release() {
        assert!(
            field_survives_binding(|_| choose(fresh_array(), fresh_array())),
            "no leaf reads the field: nothing is aliased"
        );
    }

    /// `fn pick() { return c ? self.data : <fresh>; }` pushed after `grow`.
    fn push_branching_accessor(p: &mut HirProgram, class: TypeId) {
        p.push_function(fn_with_body("grow", vec![store_stmt(class, fresh_array())]));
        let pick = choose(field_read(class), fresh_array());
        let ret = HirStmt::new(HirStmtKind::Return(Some(pick)), sp());
        p.push_function(fn_with_body("pick", vec![ret]));
    }

    #[test]
    fn test_field_plan_accessor_returning_a_field_through_a_branch_is_recorded() {
        let mut p = HirProgram::new();
        let class = array_field_class(&mut p, "Buffer", None);
        push_branching_accessor(&mut p, class);
        let plan = solve(&p);
        assert!(
            plan.is_viewed(class, FieldIndex::new(0)),
            "`return c ? self.data : x` hands the caller a view of the field"
        );
        assert!(
            plan.lookup(class, FieldIndex::new(0)).is_some(),
            "an accessor alone, never bound, disqualifies nothing"
        );
    }

    #[test]
    fn test_field_plan_bound_branching_accessor_view_disqualifies() {
        let mut p = HirProgram::new();
        let class = array_field_class(&mut p, "Buffer", None);
        push_branching_accessor(&mut p, class);
        p.push_function(fn_with_body(
            "user",
            vec![bind_stmt(accessor_call()), store_stmt(class, fresh_array())],
        ));
        assert!(
            solve(&p).lookup(class, FieldIndex::new(0)).is_none(),
            "binding a call to a function that returns the field on one branch holds the view"
        );
    }

    #[test]
    fn test_field_plan_accessor_call_bound_through_a_branch_disqualifies() {
        assert!(
            !field_survives_user(|class| vec![
                bind_stmt(choose(accessor_call(), fresh_array())),
                store_stmt(class, fresh_array()),
            ]),
            "`let v = c ? h.raw() : x` holds the accessor's view on one branch"
        );
    }

    #[test]
    fn test_field_plan_accessor_call_bound_through_a_cast_and_a_branch_disqualifies() {
        assert!(
            !field_survives_user(|class| vec![
                bind_stmt(widened(choose(widened(accessor_call()), fresh_array(),))),
                store_stmt(class, fresh_array()),
            ]),
            "a cast around the branch and around the call hides neither"
        );
    }

    // ── A nullable slot's stores ────────────────────────────────────

    /// A program whose `make` returns a fresh array, and whose `grow` stores
    /// `value(make())` into `Buffer.data`.
    fn stores_make_result(value: impl FnOnce(HirExpr) -> HirExpr) -> bool {
        let mut p = HirProgram::new();
        let class = array_field_class(&mut p, "Buffer", None);
        let make_call = expr(
            dyn_array_ty(),
            HirExprKind::Call(HirCallExpr {
                target: HirCallTarget::Function(FunctionId::new(1)),
                args: Vec::new(),
                callee_span: sp(),
                effect: Default::default(),
            }),
        );
        p.push_function(fn_with_body(
            "grow",
            vec![store_stmt(class, value(make_call))],
        ));
        let mut make = fn_with_body(
            "make",
            vec![HirStmt::new(HirStmtKind::Return(Some(fresh_array())), sp())],
        );
        make.return_type = dyn_array_ty();
        p.push_function(make);
        solve(&p).lookup(class, FieldIndex::new(0)).is_some()
    }

    #[test]
    fn test_field_plan_store_of_an_owner_handing_call_is_eligible() {
        assert!(
            stores_make_result(|call| call),
            "the call hands its fresh result over: a unique move-in"
        );
    }

    /// The store of a nullable slot widens the call's result; the widening does
    /// not change who owns it.
    #[test]
    fn test_field_plan_store_of_a_widened_owner_handing_call_is_eligible() {
        assert!(
            stores_make_result(widened),
            "`m.cur = make(1)` stores `make(1) as T | null`"
        );
    }

    #[test]
    fn test_field_plan_store_of_a_widened_opaque_call_still_disqualifies() {
        let mut p = HirProgram::new();
        let class = array_field_class(&mut p, "Buffer", None);
        let opaque = expr(
            dyn_array_ty(),
            HirExprKind::Call(HirCallExpr {
                target: HirCallTarget::Function(FunctionId::new(9)),
                args: Vec::new(),
                callee_span: sp(),
                effect: Default::default(),
            }),
        );
        p.push_function(fn_with_body(
            "grow",
            vec![store_stmt(class, widened(opaque))],
        ));
        assert!(solve(&p).lookup(class, FieldIndex::new(0)).is_none());
    }

    /// `class Label { text : string }` and a method storing a fresh concat
    /// into it.
    fn label_storing_a_concat() -> (HirProgram, TypeId) {
        let mut p = HirProgram::new();
        let label = p.push_type(HirTypeDef::Class {
            name: "Label".to_string(),
            base: None,
            traits: Vec::new(),
            fields: vec![HirField {
                name: "text".to_string(),
                ty: HirType::String,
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
        let concat = expr(HirType::String, HirExprKind::StringConcat { parts: vec![] });
        p.push_function(fn_with_body("rename", vec![store_stmt(label, concat)]));
        (p, label)
    }

    /// The overwrite reclaim of a `string` field reads the payload decision the
    /// destructor was written from. With the decision saying the field owns no
    /// buffer, no store may free one; deciding again here would answer
    /// differently from the destructor of the same field.
    #[test]
    fn test_field_plan_string_field_reads_the_stamped_payload_decision() {
        let (mut p, label) = label_storing_a_concat();
        p.set_field_payloads(FieldPayloadOwnership {
            owned_strings: HashSet::from([FieldSlot {
                origin: label,
                index: FieldIndex::new(0),
            }]),
            shared_slots: HashSet::new(),
        });
        assert!(
            solve(&p).lookup(label, FieldIndex::new(0)).is_some(),
            "control: the stamped decision owns the field, so its stores reclaim"
        );
        p.set_field_payloads(FieldPayloadOwnership::default());
        assert!(
            solve(&p).lookup(label, FieldIndex::new(0)).is_none(),
            "a field the stamp says owns no buffer must not be reclaimed"
        );
    }

    /// `fn identity(xs) { return xs; }`, whose result is its one argument.
    fn push_identity(p: &mut HirProgram, alias: ResultAlias) -> FunctionId {
        let xs = expr(dyn_array_ty(), HirExprKind::Param(ParamId::new(0)));
        let ret = HirStmt::new(HirStmtKind::Return(Some(xs)), sp());
        let mut identity = fn_with_body("identity", vec![ret]);
        identity.return_type = dyn_array_ty();
        identity.set_result_alias(alias);
        p.push_function(identity)
    }

    fn array_call(function: FunctionId, arg: HirExpr) -> HirExpr {
        expr(
            dyn_array_ty(),
            HirExprKind::Call(HirCallExpr {
                target: HirCallTarget::Function(function),
                args: vec![arg],
                callee_span: sp(),
                effect: Default::default(),
            }),
        )
    }

    /// The plan of `Buffer.data` when a body made of `body(class, identity)`
    /// runs beside the writer `grow`.
    fn plan_beside_identity(
        alias: ResultAlias,
        body: impl FnOnce(TypeId, FunctionId) -> Vec<HirStmt>,
    ) -> (FieldPlan, TypeId) {
        let mut p = HirProgram::new();
        let class = array_field_class(&mut p, "Buffer", None);
        p.push_function(fn_with_body("grow", vec![store_stmt(class, fresh_array())]));
        let identity = push_identity(&mut p, alias);
        p.push_function(fn_with_body("user", body(class, identity)));
        (solve(&p), class)
    }

    fn return_of(value: HirExpr) -> Vec<HirStmt> {
        vec![HirStmt::new(HirStmtKind::Return(Some(value)), sp())]
    }

    const FIRST_ARGUMENT: ResultAlias = ResultAlias::Input { index: 0 };

    #[test]
    fn test_field_plan_field_returned_through_a_call_makes_an_accessor() {
        let (plan, class) = plan_beside_identity(FIRST_ARGUMENT, |class, same| {
            return_of(array_call(same, field_read(class)))
        });
        assert!(
            plan.is_viewed(class, FieldIndex::new(0)),
            "the caller receives the field"
        );
    }

    #[test]
    fn test_field_plan_field_returned_through_two_calls_makes_an_accessor() {
        let (plan, class) = plan_beside_identity(FIRST_ARGUMENT, |class, same| {
            return_of(array_call(same, array_call(same, field_read(class))))
        });
        assert!(plan.is_viewed(class, FieldIndex::new(0)));
    }

    #[test]
    fn test_field_plan_field_returned_through_a_call_on_one_branch_is_an_accessor() {
        let (plan, class) = plan_beside_identity(FIRST_ARGUMENT, |class, same| {
            let branch = expr(
                dyn_array_ty(),
                HirExprKind::Ternary(HirConditional {
                    cond: Box::new(expr(HirType::Bool, HirExprKind::BoolLiteral(true))),
                    then_expr: Box::new(array_call(same, field_read(class))),
                    else_expr: Box::new(fresh_array()),
                }),
            );
            return_of(branch)
        });
        assert!(plan.is_viewed(class, FieldIndex::new(0)));
    }

    /// An unread callee may hand its argument back: the field must not be
    /// released under a caller that may hold it.
    #[test]
    fn test_field_plan_field_returned_through_an_unread_callee_is_an_accessor() {
        for alias in [ResultAlias::AnyInput, ResultAlias::Unread] {
            let (plan, class) = plan_beside_identity(alias, |class, callee| {
                return_of(array_call(callee, field_read(class)))
            });
            assert!(plan.is_viewed(class, FieldIndex::new(0)), "{alias:?}");
        }
    }

    /// The control: a callee that names no argument read the field and gave back
    /// storage of its own, so the field keeps its release.
    #[test]
    fn test_field_plan_field_lent_to_a_callee_naming_no_argument_is_no_accessor() {
        let (plan, class) = plan_beside_identity(ResultAlias::NoInput, |class, copy| {
            return_of(array_call(copy, field_read(class)))
        });
        assert!(!plan.is_viewed(class, FieldIndex::new(0)));
        assert!(
            plan.lookup(class, FieldIndex::new(0)).is_some(),
            "the displaced value is freed"
        );
    }

    #[test]
    fn test_field_plan_field_stored_through_a_call_disqualifies() {
        let (plan, class) = plan_beside_identity(FIRST_ARGUMENT, |class, same| {
            vec![store_stmt(class, array_call(same, field_read(class)))]
        });
        assert!(
            plan.lookup(class, FieldIndex::new(0)).is_none(),
            "a second holder of the buffer"
        );
    }

    #[test]
    fn test_field_plan_field_bound_through_a_call_across_a_store_disqualifies() {
        let (plan, class) = plan_beside_identity(FIRST_ARGUMENT, |class, same| {
            vec![
                bind_stmt(array_call(same, field_read(class))),
                store_stmt(class, fresh_array()),
                statement(held_view_slot_read()),
            ]
        });
        assert!(
            plan.lookup(class, FieldIndex::new(0)).is_none(),
            "the store would free the buffer the local reads"
        );
    }
}

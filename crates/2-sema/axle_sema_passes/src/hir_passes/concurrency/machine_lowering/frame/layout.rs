//! Coroutine frame synthesis — one `HirTypeDef::Struct` per machine.
//!
//! Layout contract (word 0 is load-bearing — the runtime pump reads
//! it without knowing the rest):
//!
//! ```text
//! field 0                __state : i64
//! fields 1..=P           the function's parameters, moved in by CoroCreate
//! fields P+1..=P+L       every body local but those a pattern binds
//! fields P+L+1..         per await site: __pend_k (the inner handle), then
//!                        __deadline_k when the wait has one
//! ```
//!
//! A name a `for-of` or a `match` arm binds stays a local of the resume
//! function: the construct stores it itself, and no wait is cut inside an arm or
//! a loop that is still a `for-of`, so the name never has to outlive a resume.

use std::collections::{HashMap, HashSet};

use axle_diagnostics::Span;
use axle_hir_core::ids::{LocalId, ParamId, TypeId};
use axle_hir_core::naming::{
    machine_deadline_field_name, machine_frame_name, machine_pend_field_name, Visibility,
    MACHINE_STATE_FIELD, MACHINE_STATE_FIELD_INDEX,
};
use axle_hir_core::ty::HirType;
use axle_hir_core::verdict::{FrameFieldDrop, SlotClaim, SlotDropKind};

use axle_hir::expr::{HirExpr, HirExprKind};
use axle_hir::program::{HirField, HirParameter, HirProgram, HirTypeDef};
use axle_hir::stmt::ReleasedStorage;

/// Field-index map for one frame: where each rewritten reference
/// lands. Pend slots are appended on demand by the segmenter.
pub(in super::super) struct FrameLayout {
    pub(in super::super) type_id: TypeId,
    pub(super) params: HashMap<ParamId, u32>,
    /// The receiver's `ParamId` when the function is an instance method.
    /// The body spells a receiver read `HirExprKind::SelfExpr`, never
    /// `Param(id)`, so the rewriter needs this to find the promoted field;
    /// without it `self.field` reads off the frame pointer instead of the
    /// object. `None` for a free function or a static method.
    pub(super) self_param: Option<ParamId>,
    pub(in super::super) locals: HashMap<LocalId, u32>,
    /// The frame fields **no scope exit in the body releases**, so the teardown
    /// is the last releaser of each — the locals flagged `owns_ffi_string`.
    ///
    /// Recorded here rather than found by [`super::release_nulling`], whose
    /// evidence *is* a release statement. `lower_one` unions the two sources; a
    /// field of both, which a loop binds again ([`super::rebound_strings`]), is
    /// filed once.
    pub(in super::super) sole_owned_fields: Vec<FrameFieldDrop>,
    /// The field index the first wait slot takes: every field from here on is a
    /// handle or a deadline a wait filed, since only the segmenter appends after
    /// the layout is built.
    first_wait_slot_index: u32,
    /// Next free field index.
    next_index: u32,
}

impl FrameLayout {
    /// Where a release in place finds its value once the locals are on the
    /// frame. A local a pattern binds has no field and keeps its slot.
    pub(super) fn storage_of(&self, storage: ReleasedStorage) -> ReleasedStorage {
        storage
            .local()
            .and_then(|local| self.locals.get(&local))
            .map_or(storage, |&field| ReleasedStorage::FrameField(field))
    }

    /// Whether `handle` reads one of this frame's pend slots: the handle of an
    /// await the segmenter split the body at, whose consume sits behind a
    /// readiness guard.
    pub(in super::super) fn is_pend_read(&self, handle: &HirExpr) -> bool {
        match &handle.kind {
            HirExprKind::Field(field) if field.origin == self.type_id => {
                field.index >= self.first_wait_slot_index
            }
            _ => false,
        }
    }

    /// The frame fields that hold `locals`.
    pub(in super::super) fn fields_of(&self, locals: &HashSet<LocalId>) -> HashSet<u32> {
        locals
            .iter()
            .filter_map(|local| self.locals.get(local).copied())
            .collect()
    }

    /// The drops for the arguments moved into this frame that the frame may
    /// have to release.
    ///
    /// A refcounted parameter and the receiver are left out, as is any field
    /// the body hands on (`handed_on`). An `own` parameter is the frame's at
    /// every creation; a borrowed one only where the creation gives it up, so
    /// its entry says so and each creation settles it.
    pub(in super::super) fn moved_in_param_drops(
        &self,
        params: &[HirParameter],
        handed_on: &HashSet<u32>,
        handle_classes: &HashSet<TypeId>,
    ) -> Vec<FrameFieldDrop> {
        params
            .iter()
            .filter(|p| !p.ty.is_strong_refcounted() && self.self_param != Some(p.id))
            .filter_map(|p| {
                let field = *self.params.get(&p.id)?;
                if handed_on.contains(&field) {
                    return None;
                }
                let claim = match p.ownership.retains_argument() {
                    true => SlotClaim::Always,
                    false => SlotClaim::LentArgument,
                };
                match SlotDropKind::of_value(&p.ty, handle_classes) {
                    Some(kind @ SlotDropKind::Owned(_)) => {
                        Some(FrameFieldDrop { field, kind, claim })
                    }
                    Some(_) | None => None,
                }
            })
            .collect()
    }

    /// Append a `__pend_k` slot of `handle_ty`, the awaited `Future<T>`.
    pub(in super::super) fn add_pend_slot(
        &mut self,
        program: &mut HirProgram,
        handle_ty: HirType,
        span: Span,
    ) -> Option<u32> {
        self.add_slot(program, machine_pend_field_name, handle_ty, span)
    }

    /// Append a `__deadline_k` slot, the instant a wait ends at.
    pub(in super::super) fn add_deadline_slot(
        &mut self,
        program: &mut HirProgram,
        span: Span,
    ) -> Option<u32> {
        self.add_slot(program, machine_deadline_field_name, HirType::I64, span)
    }

    /// Append a slot to the frame struct and return its field index.
    ///
    /// The index is committed only when the push succeeds: `next_index`
    /// advances after the field lands, so a returned index always names a
    /// field that exists (a stale index would make codegen emit a
    /// `struct_gep` past the frame bounds — silent heap corruption).
    /// `None` when `type_id` does not resolve to its `Struct` — a
    /// `build_for` / `push_type` drift the caller surfaces as a diagnostic
    /// (E0001) rather than an ICE, keeping the pass infallible for the
    /// pipeline.
    fn add_slot(
        &mut self,
        program: &mut HirProgram,
        name_at: fn(u32) -> String,
        ty: HirType,
        span: Span,
    ) -> Option<u32> {
        let idx = self.next_index;
        let fields = frame_fields_mut(program, self.type_id)?;
        fields.push(HirField {
            name: name_at(idx),
            ty,
            span,
            visibility: Visibility::Public,
        });
        self.next_index += 1;
        Some(idx)
    }
}

/// Return a mutable reference to the `fields` vec of the frame struct
/// identified by `tid`. Returns `None` when the `TypeId` is out of
/// range or resolves to a non-`Struct` def — both of which violate the
/// invariant that `build_for` always pushes a `Struct`. The caller
/// propagates the `None` as a typed internal diagnostic (E0001) instead
/// of aborting, so a synthesis drift is a reported compiler bug.
fn frame_fields_mut(program: &mut HirProgram, tid: TypeId) -> Option<&mut Vec<HirField>> {
    let (_, def) = program.types.get_mut(tid.0 as usize)?;
    if let HirTypeDef::Struct { fields, .. } = def {
        Some(fields)
    } else {
        None
    }
}

/// Synthesise the frame class for `program.functions[idx]`
/// (post-freeze append, the `synth_destructors` precedent: fresh `TypeId`,
/// no existing id shifts) and return its layout map.
pub(in super::super) fn build_for(program: &mut HirProgram, idx: usize, span: Span) -> FrameLayout {
    let f = &program.functions[idx];
    // The state word occupies `MACHINE_STATE_FIELD_INDEX`; pushing it first
    // into the empty vec is what makes that index hold.
    let mut fields = Vec::new();
    debug_assert_eq!(fields.len() as u32, MACHINE_STATE_FIELD_INDEX);
    fields.push(HirField {
        name: MACHINE_STATE_FIELD.to_string(),
        ty: HirType::I64,
        span,
        visibility: Visibility::Public,
    });
    let self_param = f.kind.self_param();
    let mut params = HashMap::new();
    for p in &f.params {
        params.insert(p.id, fields.len() as u32);
        fields.push(HirField {
            name: p.name.clone(),
            ty: p.ty.clone(),
            span,
            visibility: Visibility::Public,
        });
    }
    let mut locals = HashMap::new();
    let mut sole_owned_fields = Vec::new();
    let bound_by_patterns = f.body.locals_bound_by_patterns();
    for l in f
        .locals
        .iter()
        .filter(|l| !bound_by_patterns.contains(&l.id))
    {
        let field_index = fields.len() as u32;
        locals.insert(l.id, field_index);
        if l.owns_ffi_string {
            sole_owned_fields.push(FrameFieldDrop {
                field: field_index,
                kind: SlotDropKind::String,
                claim: SlotClaim::Always,
            });
        }
        fields.push(HirField {
            name: l.name.clone(),
            ty: l.ty.clone(),
            span,
            visibility: Visibility::Public,
        });
    }
    let next_index = fields.len() as u32;
    let name = machine_frame_name(&f.name);
    // The coroutine frame is a pure data layout — state word, moved-in params,
    // frame-resident locals, pending-handle slots — accessed only through the
    // frame pointer. It is never `new`'d, `is`-checked or trait-dispatched, so
    // it is a `Struct`, not a `Class`: no `__type_id` RTTI header, field indices
    // 0-based as the coro lowering addresses them.
    let type_id = program.push_type(HirTypeDef::Struct {
        name,
        fields,
        traits: Vec::new(),
        methods: Vec::new(),
        // A coroutine frame is synthesised per concrete function, so it is
        // never generic: the resume machine addresses its fields by index.
        type_params: Vec::new(),
        type_args: Vec::new(),
        template_id: None,
        span,
    });
    FrameLayout {
        type_id,
        params,
        self_param,
        locals,
        sole_owned_fields,
        first_wait_slot_index: next_index,
        next_index,
    }
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir_core::ids::HirNodeId;
    use axle_hir_core::verdict::MachineForm;

    use axle_hir::program::{HirFunction, HirLocal, HirParameter};
    use axle_hir::stmt::{HirBlock, HirForOfStmt, HirForPattern, HirStmt, HirStmtKind};

    use super::*;

    fn sp() -> Span {
        Span::new(0, 1)
    }

    /// `machine f(x: i32): i32 { … }` with one `String` local flagged
    /// `owns_ffi_string`, so `build_for`'s owned-string recording is
    /// exercised.
    fn program_with_a_machine() -> HirProgram {
        let mut p = HirProgram::new();
        p.push_function(HirFunction {
            name: "f".to_string(),
            machine: MachineForm::Unlowered,
            params: vec![HirParameter {
                id: ParamId::new(0),
                name: "x".to_string(),
                ty: HirType::I32,
                ..HirParameter::default()
            }],
            locals: vec![HirLocal {
                id: LocalId::new(0),
                name: "r".to_string(),
                ty: HirType::String,
                span: sp(),
                owns_ffi_string: true,
                ..HirLocal::default()
            }],
            body: HirBlock::new(Vec::new(), sp()),
            span: sp(),
            ..Default::default()
        });
        p
    }

    #[test]
    fn test_build_for_frame_layout_state_params_locals_order() {
        let mut p = program_with_a_machine();
        let layout = build_for(&mut p, 0, sp());
        // The state word occupies field 0; params then locals follow.
        let HirTypeDef::Struct { fields, .. } = p.type_def(layout.type_id) else {
            panic!("frame must be a Struct");
        };
        assert_eq!(fields.len(), 3, "state + one param + one local");
        assert_eq!(fields[0].name, MACHINE_STATE_FIELD, "word 0 is the state");
        assert_eq!(fields[0].ty, HirType::I64);
        assert_eq!(fields[1].name, "x", "param follows the state word");
        assert_eq!(fields[2].name, "r", "local follows the params");
        assert_eq!(layout.params.get(&ParamId::new(0)), Some(&1));
        assert_eq!(layout.locals.get(&LocalId::new(0)), Some(&2));
        assert_eq!(layout.next_index, 3, "pend slots grow from past the locals");
    }

    /// A `for-of` over nothing in particular, which stores `x` itself.
    fn loop_that_binds(x: LocalId) -> HirStmt {
        HirStmt::new(
            HirStmtKind::ForOf(HirForOfStmt {
                pattern: HirForPattern::Identifier(x),
                iterable: HirExpr::new(
                    HirNodeId::new(0),
                    sp(),
                    HirType::I32,
                    HirExprKind::IntLiteral(1),
                ),
                body: HirBlock::new(Vec::new(), sp()),
                bounds_prechecks: Vec::new(),
                has_outer_continue: false,
                meta: Default::default(),
            }),
            sp(),
        )
    }

    #[test]
    fn test_build_for_a_name_a_pattern_binds_is_no_field() {
        const BOUND: LocalId = LocalId::new(1);
        let mut p = program_with_a_machine();
        let f = &mut p.functions[0];
        f.locals.push(HirLocal {
            id: BOUND,
            name: "x".to_string(),
            ty: HirType::I32,
            span: sp(),
            ..HirLocal::default()
        });
        f.body.stmts.push(loop_that_binds(BOUND));

        let layout = build_for(&mut p, 0, sp());

        assert_eq!(layout.locals.get(&BOUND), None);
        assert_eq!(layout.locals.get(&LocalId::new(0)), Some(&2));
    }

    #[test]
    fn test_add_pend_slot_pushes_contiguous_indices() {
        let mut p = program_with_a_machine();
        let mut layout = build_for(&mut p, 0, sp());
        let first = layout.add_pend_slot(&mut p, HirType::Future(Box::new(HirType::I32)), sp());
        let second = layout.add_pend_slot(&mut p, HirType::Future(Box::new(HirType::I64)), sp());
        assert_eq!(first, Some(3), "first pend slot lands past the locals");
        assert_eq!(second, Some(4), "the second is contiguous with the first");
        let HirTypeDef::Struct { fields, .. } = p.type_def(layout.type_id) else {
            panic!("frame must be a Struct");
        };
        assert_eq!(fields.len(), 5, "state + param + local + two pend slots");
        assert!(fields[3].name.starts_with("__pend"));
        assert!(fields[4].name.starts_with("__pend"));
        assert_eq!(
            layout.next_index, 5,
            "index advances once per successful push"
        );
    }

    /// A `FrameLayout` whose `type_id` resolves to a non-`Struct` def yields
    /// `None` (a reported compiler bug) rather than a `.expect` panic. The
    /// index counter must not advance on a failed push.
    #[test]
    fn test_add_pend_slot_non_struct_frame_returns_none() {
        let mut p = HirProgram::new();
        let alias = p.push_type(HirTypeDef::Alias {
            name: "NotAFrame".to_string(),
            target: HirType::I32,
            span: sp(),
        });
        let mut layout = FrameLayout {
            self_param: None,
            type_id: alias,
            params: HashMap::new(),
            locals: HashMap::new(),
            sole_owned_fields: Vec::new(),
            first_wait_slot_index: 0,
            next_index: 1,
        };
        let result = layout.add_pend_slot(&mut p, HirType::Future(Box::new(HirType::I32)), sp());
        assert_eq!(
            result, None,
            "a non-Struct frame is a drift, reported not an ICE"
        );
        assert_eq!(
            layout.next_index, 1,
            "a failed push must not advance the field index"
        );
    }
}

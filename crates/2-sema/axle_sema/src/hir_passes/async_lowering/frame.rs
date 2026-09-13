//! Coroutine frame synthesis — one `HirTypeDef::Struct` per async fn.
//!
//! Layout contract (word 0 is load-bearing — the runtime pump reads
//! it without knowing the rest):
//!
//! ```text
//! field 0                __state : i64
//! fields 1..=P           the function's parameters, moved in by CoroCreate
//! fields P+1..=P+L       every body local (MVP: all hoisted)
//! fields P+L+1..         __pend_k, one per await site (the inner handle)
//! ```

use std::collections::HashMap;

use axle_diagnostics::Span;
use axle_hir::naming::{
    async_frame_name, async_pend_field_name, ASYNC_STATE_FIELD, ASYNC_STATE_FIELD_INDEX,
};
use axle_hir::{HirField, HirProgram, HirType, HirTypeDef, LocalId, ParamId, TypeId, Visibility};

/// Field-index map for one frame: where each rewritten reference
/// lands. Pend slots are appended on demand by the segmenter.
pub(super) struct FrameLayout {
    pub(super) type_id: TypeId,
    pub(super) params: HashMap<ParamId, u32>,
    /// The receiver's `ParamId` when the function is an instance method.
    /// The body spells a receiver read `HirExprKind::SelfExpr`, never
    /// `Param(id)`, so the rewriter needs this to find the promoted field;
    /// without it `self.field` reads off the frame pointer instead of the
    /// object. `None` for a free function or a static method.
    pub(super) self_param: Option<ParamId>,
    pub(super) locals: HashMap<LocalId, u32>,
    /// Frame-field indices of locals sema flagged `owns_ffi_string` — the
    /// coroutine must free these on teardown (codegen emits the frame
    /// destructor from this list). See `HirFunction::async_owned_string_fields`.
    pub(super) owned_string_fields: Vec<u32>,
    /// Next free field index (pend slots grow from here).
    next_index: u32,
}

impl FrameLayout {
    /// Append a `__pend_k` slot of `handle_ty` (the awaited
    /// `Task<T>` / `Future<T>`) to the frame struct and return its
    /// field index.
    ///
    /// The index is committed only when the push succeeds: `next_index`
    /// advances after the field lands, so a returned index always names a
    /// field that exists (a stale index would make codegen emit a
    /// `struct_gep` past the frame bounds — silent heap corruption).
    /// `None` when `type_id` does not resolve to its `Struct` — a
    /// `build_for` / `push_type` drift the caller surfaces as a diagnostic
    /// (E0001) rather than an ICE, keeping the pass infallible for the
    /// pipeline.
    pub(super) fn add_pend_slot(
        &mut self,
        program: &mut HirProgram,
        handle_ty: HirType,
        span: Span,
    ) -> Option<u32> {
        let idx = self.next_index;
        let fields = frame_fields_mut(program, self.type_id)?;
        fields.push(HirField {
            name: async_pend_field_name(idx),
            ty: handle_ty,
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
/// (post-freeze append, the `synth_dtor` precedent: fresh `TypeId`,
/// no existing id shifts) and return its layout map.
pub(super) fn build_for(program: &mut HirProgram, idx: usize, span: Span) -> FrameLayout {
    let f = &program.functions[idx];
    // The state word occupies `ASYNC_STATE_FIELD_INDEX`; pushing it first
    // into the empty vec is what makes that index hold.
    let mut fields = Vec::new();
    debug_assert_eq!(fields.len() as u32, ASYNC_STATE_FIELD_INDEX);
    fields.push(HirField {
        name: ASYNC_STATE_FIELD.to_string(),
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
    let mut owned_string_fields = Vec::new();
    for l in &f.locals {
        let field_index = fields.len() as u32;
        locals.insert(l.id, field_index);
        if l.owns_ffi_string {
            owned_string_fields.push(field_index);
        }
        fields.push(HirField {
            name: l.name.clone(),
            ty: l.ty.clone(),
            span,
            visibility: Visibility::Public,
        });
    }
    let next_index = fields.len() as u32;
    let name = async_frame_name(&f.name);
    // The coroutine frame is a pure data layout — state word, moved-in
    // params, frame-resident locals, pending-handle slots — accessed only
    // through the frame pointer by the resume machine. It is never `new`'d,
    // `is`-checked, or trait-dispatched, so it is a `Struct`, not a
    // `Class`: it carries no `__type_id` RTTI header, keeping its field
    // indices 0-based exactly as the coro lowering (`coro_create`, the
    // resume state machine) addresses them.
    let type_id = program.push_type(HirTypeDef::Struct {
        name,
        fields,
        implements: Vec::new(),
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
        owned_string_fields,
        next_index,
    }
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir::{HirBlock, HirFunction, HirLocal, HirParameter};

    use super::*;

    fn sp() -> Span {
        Span::new(0, 1)
    }

    /// `async fn f(x: i32): i32 { … }` with one `String` local flagged
    /// `owns_ffi_string`, so `build_for`'s owned-string recording is
    /// exercised.
    fn program_with_async_fn() -> HirProgram {
        let mut p = HirProgram::new();
        p.push_function(HirFunction {
            name: "f".to_string(),
            is_async: true,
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
        let mut p = program_with_async_fn();
        let layout = build_for(&mut p, 0, sp());
        // The state word occupies field 0; params then locals follow.
        let HirTypeDef::Struct { fields, .. } = p.type_def(layout.type_id) else {
            panic!("frame must be a Struct");
        };
        assert_eq!(fields.len(), 3, "state + one param + one local");
        assert_eq!(fields[0].name, ASYNC_STATE_FIELD, "word 0 is the state");
        assert_eq!(fields[0].ty, HirType::I64);
        assert_eq!(fields[1].name, "x", "param follows the state word");
        assert_eq!(fields[2].name, "r", "local follows the params");
        assert_eq!(layout.params.get(&ParamId::new(0)), Some(&1));
        assert_eq!(layout.locals.get(&LocalId::new(0)), Some(&2));
        assert_eq!(layout.next_index, 3, "pend slots grow from past the locals");
    }

    #[test]
    fn test_build_for_records_owned_string_field_index() {
        let mut p = program_with_async_fn();
        let layout = build_for(&mut p, 0, sp());
        // The `String` local flagged `owns_ffi_string` is recorded at its
        // frame-field index (2) so codegen frees it on teardown.
        assert_eq!(
            layout.owned_string_fields,
            vec![2],
            "the owned-string local's field index is recorded"
        );
    }

    #[test]
    fn test_add_pend_slot_pushes_contiguous_indices() {
        let mut p = program_with_async_fn();
        let mut layout = build_for(&mut p, 0, sp());
        let first = layout.add_pend_slot(&mut p, HirType::Future(Box::new(HirType::I32)), sp());
        let second = layout.add_pend_slot(&mut p, HirType::Task(Box::new(HirType::I32)), sp());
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

    /// The hardened drift path: a `FrameLayout` whose `type_id` resolves to
    /// a non-`Struct` def yields `None` (a reported compiler bug) instead of
    /// the former `.expect` panic. The index counter must not advance on a
    /// failed push.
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
            owned_string_fields: Vec::new(),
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

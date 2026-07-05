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
use axle_hir::{HirField, HirProgram, HirType, HirTypeDef, LocalId, ParamId, TypeId};

/// Field-index map for one frame: where each rewritten reference
/// lands. Pend slots are appended on demand by the segmenter.
pub(super) struct FrameLayout {
    pub(super) type_id: TypeId,
    pub(super) params: HashMap<ParamId, u32>,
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
    pub(super) fn add_pend_slot(
        &mut self,
        program: &mut HirProgram,
        handle_ty: HirType,
        span: Span,
    ) -> u32 {
        let idx = self.next_index;
        // Require the push to succeed before committing the index.
        // `type_id` was `push_type`'d by `build_for` in this same pass, so
        // the slot must exist and be a Struct. An `if let` that silently
        // skips the push would return an index for a field that was never
        // created — codegen would then emit a `struct_gep` past the frame
        // bounds (silent heap corruption). Failing loudly here keeps the
        // invariant non-representable as a silent state.
        let fields = frame_fields_mut(program, self.type_id).expect(
            "async frame TypeId must resolve to its freshly push_type'd Struct — \
             build_for synthesises the frame in this same pass. Reaching here with \
             a missing or non-Struct entry is an async_lowering compiler bug",
        );
        fields.push(HirField {
            name: async_pend_field_name(idx),
            ty: handle_ty,
            span,
        });
        self.next_index += 1;
        idx
    }
}

/// Return a mutable reference to the `fields` vec of the frame struct
/// identified by `tid`. Returns `None` when the `TypeId` is out of
/// range or resolves to a non-`Struct` def — both of which violate the
/// invariant that `build_for` always pushes a `Struct`. Callers use
/// `.expect(invariant_message)` per CONV-022 so the violation panics
/// with a meaningful message instead of a bare index fault.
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
    });
    let mut params = HashMap::new();
    for p in &f.params {
        params.insert(p.id, fields.len() as u32);
        fields.push(HirField {
            name: p.name.clone(),
            ty: p.ty.clone(),
            span,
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
        span,
    });
    FrameLayout {
        type_id,
        params,
        locals,
        owned_string_fields,
        next_index,
    }
}

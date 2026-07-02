//! Remap of a reconstructed generic stdlib body onto the user program.
//!
//! - [`remap_stdlib_body`] translates every stdlib-build id the carried body
//!   holds (`TypeId` / `FunctionId` / `StringId`) into the user program
//!   through the prepared name maps, and mints a fresh `HirNodeId` per node.
//!   It drives the shared [`axle_hir::HirTypeIdRewrite`] with hash-map
//!   closures (`rewrite_match_arms = true`, since this is the final remap —
//!   no later per-arm resolution). Unlike generic-body substitution
//!   (`super::instantiate::body_subst`) it does NOT substitute `TypeParam`
//!   or resolve `match type`; the template stays generic.
//!
//! - [`MethodSlotRemapper`] retargets self-class `Method` call-target
//!   *slots* once the user method table is final (the ctor shifts them).
//!
//! The exhaustive id-bearing skeleton both walkers share lives in
//! `axle_hir::HirTypeIdRewrite`. The read-only build-side collector
//! (`axle_stdlib::build_modules::metadata::BodyRefCollector`) must enumerate
//! the **same** id set or a stdlib id leaks into the user program (silent IR
//! corruption, CONV-001).

use std::collections::HashMap;

use super::instantiate::map_user_ids;
use axle_hir::visitor::HirVisitMut;
use axle_hir::{
    FunctionId, HirBlock, HirCallTarget, HirType, HirTypeIdRewrite, MethodId, NodeIdAllocator,
    StringId, TypeId,
};

/// Remap a deserialised stdlib template body in place: translate every
/// embedded id through the prepared maps and re-allocate node ids.
pub(super) fn remap_stdlib_body(
    body: &mut HirBlock,
    type_map: &HashMap<TypeId, TypeId>,
    fn_map: &HashMap<FunctionId, FunctionId>,
    string_map: &HashMap<StringId, StringId>,
    ids: &mut NodeIdAllocator,
) {
    let map_tid = |id: TypeId| type_map.get(&id).copied().unwrap_or(id);
    let map_ty = |ty: &HirType| map_user_ids(ty, &map_tid);
    let map_fid = |fid: FunctionId| fn_map.get(&fid).copied().unwrap_or(fid);
    let map_sid = |sid: StringId| string_map.get(&sid).copied().unwrap_or(sid);
    let mut rw = HirTypeIdRewrite {
        ids,
        map_tid: &map_tid,
        map_ty: &map_ty,
        map_fid: &map_fid,
        map_sid: &map_sid,
        rewrite_match_arms: true,
    };
    rw.visit_block(body);
}

/// Rewrites self-class `Method` call-target slots through a prepared
/// `stdlib slot → user slot` map. Only `visit_call_target` is overridden;
/// the default walk reaches every call target.
pub(super) struct MethodSlotRemapper<'a> {
    pub(super) class: TypeId,
    pub(super) slot_map: &'a [Option<MethodId>],
}

impl<'a> HirVisitMut for MethodSlotRemapper<'a> {
    fn visit_call_target(&mut self, target: &mut HirCallTarget) {
        if let HirCallTarget::Method { class, method } = target {
            if *class == self.class {
                if let Some(Some(new_slot)) = self.slot_map.get(method.0 as usize) {
                    *method = *new_slot;
                }
            }
        }
    }
}

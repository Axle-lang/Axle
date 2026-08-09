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

use std::cell::RefCell;
use std::collections::HashMap;

use super::instantiate::map_user_ids;
use axle_hir::visitor::HirVisitMut;
use axle_hir::{
    FunctionId, HirBlock, HirCallTarget, HirType, HirTypeIdRewrite, MethodId, NodeIdAllocator,
    StringId, TypeId,
};

/// A stdlib-relative id the carried body referenced that no user-program
/// map entry covered — a collector / remapper lockstep break. The stdlib
/// `StringId` / `FunctionId` tables are the only stable key across two
/// independent `HirProgram`s; a body id absent from its map would otherwise
/// survive at identity and index the wrong user-table entry (a wrong string
/// literal or an out-of-range read — silent IR corruption, CONV-001). The
/// caller turns this into a metadata-drift diagnostic.
pub(super) enum IdDrift {
    /// A `StringLiteral` id absent from the re-interned string map.
    String(StringId),
    /// A free-function / resume / base-ctor id absent from the fn map.
    Function(FunctionId),
}

/// Remap a deserialised stdlib template body in place: translate every
/// embedded id through the prepared maps and re-allocate node ids.
///
/// # Errors
/// Returns [`IdDrift`] when the body carries a `StringId` / `FunctionId`
/// that no map entry covers — metadata drift that must fail loudly rather
/// than let the stdlib id leak into the user program.
pub(super) fn remap_stdlib_body(
    body: &mut HirBlock,
    type_map: &HashMap<TypeId, TypeId>,
    fn_map: &HashMap<FunctionId, FunctionId>,
    string_map: &HashMap<StringId, StringId>,
    ids: &mut NodeIdAllocator,
) -> Result<(), IdDrift> {
    // An unmapped `TypeId` deliberately stays at identity: `build_type_map`
    // drops names it cannot resolve (documented, tracked in the roadmap ledger),
    // and a stale user `TypeId` is caught downstream by assignability /
    // well-formedness. A `StringId` / `FunctionId` has no such backstop, so
    // the first missing one is recorded and raised as drift by the caller.
    let drift: RefCell<Option<IdDrift>> = RefCell::new(None);
    let record = |d: IdDrift| {
        let mut slot = drift.borrow_mut();
        if slot.is_none() {
            *slot = Some(d);
        }
    };
    let map_tid = |id: TypeId| type_map.get(&id).copied().unwrap_or(id);
    let map_ty = |ty: &HirType| map_user_ids(ty, &map_tid);
    let map_fid = |fid: FunctionId| match fn_map.get(&fid) {
        Some(mapped) => *mapped,
        None => {
            record(IdDrift::Function(fid));
            fid
        }
    };
    let map_sid = |sid: StringId| match string_map.get(&sid) {
        Some(mapped) => *mapped,
        None => {
            record(IdDrift::String(sid));
            sid
        }
    };
    let mut rw = HirTypeIdRewrite {
        ids,
        map_tid: &map_tid,
        map_ty: &map_ty,
        map_fid: &map_fid,
        map_sid: &map_sid,
        rewrite_match_arms: true,
    };
    rw.visit_block(body);
    // `take` (not `into_inner`) reads the cell without moving it — the
    // `record` / `map_*` closures still hold shared borrows of `drift`
    // until end of scope; the walk is done, so no runtime borrow is live.
    match drift.take() {
        Some(d) => Err(d),
        None => Ok(()),
    }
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

#[cfg(test)]
mod tests {
    use super::*;
    use axle_diagnostics::Span;
    use axle_hir::{HirExpr, HirExprKind, HirNodeId};

    fn string_body(sid: u32) -> HirBlock {
        let mut block = HirBlock::empty(Span::dummy());
        block.result = Some(Box::new(HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::StringLiteral(StringId::new(sid)),
        )));
        block
    }

    #[test]
    fn test_remap_stdlib_body_unmapped_string_id_reports_drift() {
        // A body StringLiteral whose id is absent from the string map is
        // metadata drift: the remap reports it instead of letting the
        // stdlib-relative id survive into the user program (miscompile).
        let mut block = string_body(7);
        let (types, fns, strings) = (HashMap::new(), HashMap::new(), HashMap::new());
        let mut ids = NodeIdAllocator::new(0);
        let res = remap_stdlib_body(&mut block, &types, &fns, &strings, &mut ids);
        assert!(matches!(res, Err(IdDrift::String(_))));
    }

    #[test]
    fn test_remap_stdlib_body_mapped_string_id_retargets_and_succeeds() {
        // A mapped id is retargeted and the remap succeeds — the nominal
        // path every collection body takes.
        let mut block = string_body(7);
        let types = HashMap::new();
        let fns = HashMap::new();
        let mut strings = HashMap::new();
        strings.insert(StringId::new(7), StringId::new(2));
        let mut ids = NodeIdAllocator::new(0);
        let res = remap_stdlib_body(&mut block, &types, &fns, &strings, &mut ids);
        assert!(res.is_ok());
        let HirExprKind::StringLiteral(sid) = block.result.unwrap().kind else {
            panic!("test fixture set a StringLiteral result");
        };
        assert_eq!(sid, StringId::new(2));
    }
}

//! Remap of a reconstructed generic stdlib body onto the user program.
//!
//! - [`remap_stdlib_body`] translates every stdlib-build id the carried body
//!   holds (`TypeId` / `FunctionId` / `StringId`) into the user program
//!   through the prepared name maps, and mints a fresh `HirNodeId` per node.
//!   It drives the shared [`axle_hir::build::HirTypeIdRewrite`] with hash-map
//!   closures (`rewrite_match_arms = true`, since this is the final remap —
//!   no later per-arm resolution). Unlike generic-body substitution
//!   (`super::instantiate::body_subst`) it does NOT substitute `TypeParam`
//!   or resolve `match type`; the template stays generic.
//!
//! - [`MethodSlotRemapper`] retargets `Method` call-target *slots* — those of
//!   the class itself and of each abstract instance it names — once the user
//!   method tables are final (the ctor shifts them).
//!
//! The exhaustive id-bearing skeleton both walkers share lives in
//! `axle_hir::build::HirTypeIdRewrite`. The read-only build-side collector
//! (`axle_stdlib::build_modules::generic_body_refs::BodyRefCollector`) must enumerate
//! the **same** id set or a stdlib id leaks into the user program (silent IR
//! corruption, CONV-001).

use std::cell::RefCell;
use std::collections::HashMap;

use axle_hir_core::ids::{FunctionId, MethodId, StringId, TypeId};
use axle_hir_core::ty::HirType;

use axle_hir::build::HirTypeIdRewrite;
use axle_hir::expr::HirCallTarget;
use axle_hir::program::NodeIdAllocator;
use axle_hir::stmt::HirBlock;
use axle_hir::visitor::HirVisitMut;

use super::instantiate::map_user_ids;

/// A stdlib-relative id the carried body referenced that no user-program
/// map entry covered — a collector / remapper lockstep break. The stdlib
/// `TypeId` / `StringId` / `FunctionId` tables are the only stable key
/// across two independent `HirProgram`s; a body id absent from its map
/// would otherwise survive at identity and index the wrong user-table
/// entry (a wrong class layout, a wrong string literal or an out-of-range
/// read — silent IR corruption, CONV-001). The caller turns this into a
/// metadata-drift diagnostic.
pub(super) enum IdDrift {
    /// A `User` type id absent from the type map: the name table the
    /// collector wrote does not cover a site the remapper reached.
    Type(TypeId),
    /// A `StringLiteral` id absent from the re-interned string map.
    String(StringId),
    /// A free-function / resume / base-ctor id absent from the fn map.
    Function(FunctionId),
}

/// Remap a deserialised stdlib template body in place: translate every
/// embedded id through the prepared maps and re-allocate node ids.
///
/// # Errors
/// Returns [`IdDrift`] when the body carries a `TypeId` / `StringId` /
/// `FunctionId` that no map entry covers — metadata drift that must fail
/// loudly rather than let the stdlib id leak into the user program.
pub(super) fn remap_stdlib_body(
    body: &mut HirBlock,
    type_map: &HashMap<TypeId, TypeId>,
    fn_map: &HashMap<FunctionId, FunctionId>,
    string_map: &HashMap<StringId, StringId>,
    ids: &mut NodeIdAllocator,
) -> Result<(), IdDrift> {
    // The three maps are complete by construction — `build_type_map` covers every name the
    // collector wrote or gives up on the whole body — so an id none covers is a site it never
    // visited, and no downstream check reads a stdlib-relative `TypeId` as wrong: it names
    // whichever user class inherited the slot. The first missing id is recorded as drift by the caller.
    let drift: RefCell<Option<IdDrift>> = RefCell::new(None);
    let record = |d: IdDrift| {
        let mut slot = drift.borrow_mut();
        if slot.is_none() {
            *slot = Some(d);
        }
    };
    let map_tid = |id: TypeId| match type_map.get(&id) {
        Some(mapped) => *mapped,
        None => {
            record(IdDrift::Type(id));
            id
        }
    };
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

/// The `stdlib slot → user slot` map of one class.
pub(super) type SlotTable = Vec<Option<MethodId>>;

/// Rewrites `Method` call-target slots through the prepared table of the class
/// each one targets. Only `visit_call_target` is overridden; the default walk
/// reaches every call target.
///
/// A slot the table has no user counterpart for is recorded in `drift` rather
/// than left at its stdlib value: the value is an index into the user table,
/// and whichever method inherited that index is what the call would dispatch
/// to. The caller raises it as metadata drift.
///
/// A `Method` target on a class with no table is recorded in `foreign` for the
/// same reason: its slot indexes a table this remapper is not handed, so the
/// value can neither be retargeted nor trusted, and the body is refused rather
/// than dispatched through a slot nobody placed.
pub(super) struct MethodSlotRemapper<'a> {
    pub(super) tables: &'a HashMap<TypeId, SlotTable>,
    /// The first slot with no user counterpart.
    pub(super) drift: Option<MethodId>,
    /// The first `Method` target on a class with no table.
    pub(super) foreign: Option<(TypeId, MethodId)>,
}

impl<'a> HirVisitMut for MethodSlotRemapper<'a> {
    fn visit_call_target(&mut self, target: &mut HirCallTarget) {
        let HirCallTarget::Method { class, method } = target else {
            return;
        };
        let Some(table) = self.tables.get(class) else {
            if self.foreign.is_none() {
                self.foreign = Some((*class, *method));
            }
            return;
        };
        match table.get(method.0 as usize) {
            Some(Some(new_slot)) => *method = *new_slot,
            Some(None) | None => {
                if self.drift.is_none() {
                    self.drift = Some(*method);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir_core::ids::HirNodeId;

    use axle_hir::expr::{HirExpr, HirExprKind};

    use super::*;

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
    fn test_remap_stdlib_body_unmapped_type_id_reports_drift() {
        // A body expression typed `User(id)` whose id the type map does not
        // cover names whichever user class inherited that slot: the remap
        // reports it instead of leaving the stdlib-relative id in place.
        let mut block = string_body(7);
        block.result.as_mut().expect("the fixture sets a result").ty =
            HirType::User(TypeId::new(9));
        let (types, fns) = (HashMap::new(), HashMap::new());
        let mut strings = HashMap::new();
        strings.insert(StringId::new(7), StringId::new(2));
        let mut ids = NodeIdAllocator::new(0);
        let res = remap_stdlib_body(&mut block, &types, &fns, &strings, &mut ids);
        assert!(matches!(res, Err(IdDrift::Type(id)) if id == TypeId::new(9)));
    }

    #[test]
    fn test_method_slot_remapper_unmapped_self_slot_reports_drift() {
        // A self-class slot with no user counterpart is recorded, not left
        // at its stdlib value; a mapped slot is retargeted.
        let class = TypeId::new(3);
        let tables = HashMap::from([(class, vec![Some(MethodId::new(4)), None])]);
        let mut remap = MethodSlotRemapper {
            tables: &tables,
            drift: None,
            foreign: None,
        };
        let mut mapped = HirCallTarget::Method {
            class,
            method: MethodId::new(0),
        };
        remap.visit_call_target(&mut mapped);
        assert!(matches!(
            mapped,
            HirCallTarget::Method { method, .. } if method == MethodId::new(4)
        ));
        assert!(remap.drift.is_none());

        let mut unmapped = HirCallTarget::Method {
            class,
            method: MethodId::new(1),
        };
        remap.visit_call_target(&mut unmapped);
        assert_eq!(remap.drift, Some(MethodId::new(1)));
    }

    /// A call on a class with no table carries that class's stdlib slot. The
    /// remapper records the target and leaves the slot alone — retargeting it
    /// through another class's table is the mis-dispatch the record exists to
    /// prevent, and the caller turns the record into a refusal.
    #[test]
    fn test_method_slot_remapper_foreign_class_slot_is_recorded_not_retargeted() {
        let class = TypeId::new(3);
        let other = TypeId::new(8);
        let tables = HashMap::from([(class, vec![Some(MethodId::new(4))])]);
        let mut remap = MethodSlotRemapper {
            tables: &tables,
            drift: None,
            foreign: None,
        };
        let mut foreign_call = HirCallTarget::Method {
            class: other,
            method: MethodId::new(0),
        };
        remap.visit_call_target(&mut foreign_call);
        assert_eq!(remap.foreign, Some((other, MethodId::new(0))));
        assert!(remap.drift.is_none(), "a foreign slot is not self-drift");
        assert!(
            matches!(foreign_call, HirCallTarget::Method { class, method }
                if class == other && method == MethodId::new(0)),
            "the slot is left untouched, not mapped through this class's table"
        );
    }

    /// A call on an abstract instance is retargeted through that instance's own
    /// table, not through the table of the class that names it.
    #[test]
    fn test_method_slot_remapper_retargets_through_the_callee_class_table() {
        let own = TypeId::new(3);
        let instance = TypeId::new(8);
        let tables = HashMap::from([
            (own, vec![Some(MethodId::new(1))]),
            (instance, vec![Some(MethodId::new(5))]),
        ]);
        let mut remap = MethodSlotRemapper {
            tables: &tables,
            drift: None,
            foreign: None,
        };
        let mut call = HirCallTarget::Method {
            class: instance,
            method: MethodId::new(0),
        };
        remap.visit_call_target(&mut call);
        assert!(matches!(
            call,
            HirCallTarget::Method { class, method }
                if class == instance && method == MethodId::new(5)
        ));
        assert!(remap.drift.is_none() && remap.foreign.is_none());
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

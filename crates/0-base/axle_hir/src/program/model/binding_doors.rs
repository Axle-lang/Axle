//! Write doors (CONV-040) for the facts the memory passes stamp on locals and
//! parameters.
//!
//! Each field stays `pub` so `..Default::default()` literals keep compiling;
//! the door names its writer: `git grep set_<fact>` lists the pass that
//! concludes it.

use super::binding::{HirLocal, HirParameter, ParamRcConvention, SlotClass};
use super::body_keep::BodyKeep;
use super::param_passing::ParamPassing;
use crate::verdict::PointerNullability;

impl HirLocal {
    /// Stamp [`Self::refcount_pair_is_net_zero`] — the fact's one write door
    /// (CONV-040).
    pub fn set_refcount_pair_is_net_zero(&mut self, net_zero: bool) {
        self.refcount_pair_is_net_zero = net_zero;
    }

    /// Stamp [`Self::slot_class`] — the fact's one write door.
    /// `hir_passes::slot_class` is the single pass that concludes it.
    pub fn set_slot_class(&mut self, slot_class: SlotClass) {
        self.slot_class = slot_class;
    }

    /// Stamp [`Self::nullability`] — the fact's one write door.
    /// `hir_passes::local_nullability` is the single pass that concludes it.
    pub fn set_nullability(&mut self, nullability: PointerNullability) {
        self.nullability = nullability;
    }

    /// Stamp [`Self::frame_reclaims_owned_graph`] — the fact's one write door.
    /// `hir_passes::escape::owned_stack` is the single pass that concludes it.
    pub fn set_frame_reclaims_owned_graph(&mut self, reclaims: bool) {
        self.frame_reclaims_owned_graph = reclaims;
    }

    /// Stamp [`Self::binder_owns_payload`] — the fact's one write door.
    /// `hir_passes::payload_binder_move` is the single pass that concludes it.
    pub fn set_binder_owns_payload(&mut self, owns: bool) {
        self.binder_owns_payload = owns;
    }

    /// Stamp [`Self::payload_moved_out`] — the fact's one write door.
    /// `hir_passes::payload_binder_move` is the single pass that concludes it.
    pub fn set_payload_moved_out(&mut self, moved: bool) {
        self.payload_moved_out = moved;
    }
}

impl HirParameter {
    /// Stamp [`Self::passing`] — the fact's one write door.
    /// `hir_passes::param_passing` is the single pass that concludes it.
    pub fn set_passing(&mut self, passing: ParamPassing) {
        self.passing = passing;
    }

    /// Stamp [`Self::body_keep`] — the fact's one write door. The stdlib
    /// synthesis is the single writer: it restates what the exporting build
    /// derived from the body.
    pub fn set_body_keep(&mut self, body_keep: BodyKeep) {
        self.body_keep = body_keep;
    }

    /// Stamp [`Self::slot_class`] — the fact's one write door.
    /// `hir_passes::slot_class` is the single pass that concludes it.
    pub fn set_slot_class(&mut self, slot_class: SlotClass) {
        self.slot_class = slot_class;
    }

    /// Stamp [`Self::nullability`] — the fact's one write door.
    /// `hir_passes::local_nullability` is the single pass that concludes it.
    pub fn set_nullability(&mut self, nullability: PointerNullability) {
        self.nullability = nullability;
    }

    /// Stamp [`Self::rc_convention`] — the fact's one write door.
    /// `hir_passes::param_rc_convention` is the single pass that concludes it.
    pub fn set_rc_convention(&mut self, rc_convention: ParamRcConvention) {
        self.rc_convention = rc_convention;
    }
}

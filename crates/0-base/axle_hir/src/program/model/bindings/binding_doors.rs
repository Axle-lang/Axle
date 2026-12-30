//! Write doors (CONV-040) for the facts the memory passes stamp on locals and
//! parameters.
//!
//! Each field stays `pub` so `..Default::default()` literals keep compiling;
//! the door names its writer: `git grep set_<fact>` lists the pass that
//! concludes it.

use axle_hir_core::ty::SlotWindow;
use axle_hir_core::verdict::{
    BodyKeep, CallerElements, ContainerMove, LaunchJoins, LocalRole, ParamAbiAttrs, ParamPassing,
    ParamRcConvention, PointerNullability, SlotClass,
};

use crate::program::model::binding::{HirLocal, HirParameter};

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

    /// Stamp [`Self::load_nonnull`] — the fact's one write door.
    /// `hir_analyses::load_abi_attrs` is the single pass that concludes it.
    pub fn set_load_nonnull(&mut self, load_nonnull: bool) {
        self.load_nonnull = load_nonnull;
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

    /// Stamp [`Self::role`] — the fact's one write door. A pass that mints a
    /// local for a purpose of its own writes it as it mints
    /// (`hir_passes::temp_local`'s `fresh_in_role`).
    pub fn set_role(&mut self, role: LocalRole) {
        self.role = role;
    }

    /// Stamp [`Self::launch_joins`] — the fact's one write door.
    /// `hir_passes::escape::handover::joined_tasks` is the single pass that
    /// concludes it.
    pub fn set_launch_joins(&mut self, launch_joins: LaunchJoins) {
        self.launch_joins = launch_joins;
    }
}

impl HirParameter {
    /// Stamp [`Self::passing`] — the fact's one write door.
    /// `hir_passes::param_passing` is the single pass that concludes it.
    pub fn set_passing(&mut self, passing: ParamPassing) {
        self.passing = passing;
    }

    /// Stamp [`Self::body_keep`] — the fact's one write door.
    /// `hir_passes::memory::param_keeps` concludes it for the bodies of the program;
    /// the stdlib synthesis restates what the exporting build derived from the others.
    pub fn set_body_keep(&mut self, body_keep: BodyKeep) {
        self.body_keep = Some(body_keep);
    }

    /// Withdraw [`Self::body_keep`], for a body that has to be read again.
    pub fn withdraw_body_keep(&mut self) {
        self.body_keep = None;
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

    /// Stamp [`Self::caller_elements`] — the fact's one write door. Drop
    /// insertion's program prelude is the single writer.
    pub fn set_caller_elements(&mut self, caller_elements: CallerElements) {
        self.caller_elements = caller_elements;
    }

    /// Stamp [`Self::abi_attrs`] whole — the fact's one write door, which three
    /// passes go through, each owning a disjoint part and handing back the
    /// whole value with only its part changed: `with_noalias` carries the source `@noalias`,
    /// `hir_analyses::param_abi_attrs` derives `nonnull` / `noundef` /
    /// `noalias`, and `hir_analyses::param_ref_attrs` derives `readonly` /
    /// `writeonly` / `nocapture`, in that order.
    pub fn set_abi_attrs(&mut self, abi_attrs: ParamAbiAttrs) {
        self.abi_attrs = abi_attrs;
    }

    /// Stamp [`ParamAbiAttrs::window`] — the fact's one write door.
    /// `hir_analyses::window_claims` is the single pass that concludes it, over
    /// the attributes the two passes before it already stamped.
    pub fn set_entry_window(&mut self, window: Option<SlotWindow>) {
        self.abi_attrs = ParamAbiAttrs {
            window,
            ..self.abi_attrs
        };
    }

    /// Stamp [`Self::rc_convention`] — the fact's one write door.
    /// `hir_passes::param_rc_convention` is the single pass that concludes it.
    pub fn set_rc_convention(&mut self, rc_convention: ParamRcConvention) {
        self.rc_convention = rc_convention;
    }

    /// Stamp [`Self::container_move`] — the fact's one write door. The reclaim
    /// rewrite of the stdlib container classes
    /// (`hir_builder::stdlib_class::instantiate::element_reclaim`) is the single
    /// writer; the stdlib synthesis restates it from the exported blob.
    pub fn set_container_move(&mut self, container_move: ContainerMove) {
        self.container_move = container_move;
    }
}

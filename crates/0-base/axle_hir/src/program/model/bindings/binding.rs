//! The two kinds of binding a function has: [`HirParameter`] and [`HirLocal`].
//!
//! A binding is lowered with its name, its type and its span. Every other field is a fact
//! a sema pass concludes about it, and codegen reads. The type of the field explains the
//! fact; the comment here says who writes it, who reads it, and what its default costs.
//!
//! These facts are on the binding, not in a table keyed by its id: a pass that rebuilds or
//! inlines a body carries them along, where a table would lose the entry in silence.

use axle_common::OwnershipKind;
use axle_diagnostics::{SourceId, SourceSpan, Span};
use axle_hir_core::ids::{LocalId, ParamId};
use axle_hir_core::ty::HirType;
use axle_hir_core::verdict::{
    BodyKeep, CallerElements, ContainerMove, LaunchJoins, LocalRole, ParamAbiAttrs, ParamPassing,
    ParamRcConvention, PointerNullability, SlotClass,
};

/// One parameter of a function — resolved name, type, ownership, id.
#[derive(Debug, Default, Clone, serde::Serialize, serde::Deserialize)]
pub struct HirParameter {
    pub id: ParamId,
    pub name: String,
    pub ty: HirType,
    pub ownership: OwnershipKind,
    pub span: Span,
    /// Whether an argument given here moves into a slot of an owned container; see
    /// [`ContainerMove`].
    ///
    /// Written by the reclaim rewrite, read by the check that refuses to use the argument
    /// afterwards (E0501).
    #[serde(default)]
    pub container_move: ContainerMove,
    /// Whether the callee may keep a `Shared<T>` argument, or only borrows it; see
    /// [`ParamRcConvention`]. A borrowed one needs no count.
    ///
    /// Written by `hir_passes::param_rc_convention`, read by `refcount_balance`. The default,
    /// `Consumes`, costs a count.
    #[serde(default)]
    pub rc_convention: ParamRcConvention,
    /// What the body keeps of the argument once the call returns; see [`BodyKeep`].
    ///
    /// `None` until the body is read. A parameter a pass adds or replaces starts there, so it
    /// never answers for the one it took the place of.
    ///
    /// Written by `hir_passes::memory::param_keeps`, and by the stdlib synthesis for a body
    /// compiled elsewhere. Not persisted: a carried generic body is read where it lands.
    #[serde(skip)]
    pub body_keep: Option<BodyKeep>,
    /// Whether the argument can be null although its type says otherwise.
    ///
    /// Written by `hir_passes::local_nullability`. Not persisted: `NonNull` is a proof over the
    /// call sites of one program, and the default withholds it.
    #[serde(skip)]
    pub nullability: PointerNullability,
    /// Whether every caller of an `own` array was the only one to hold its objects; see
    /// [`CallerElements`]. Not persisted: a proof over the call sites of one program.
    #[serde(skip)]
    pub caller_elements: CallerElements,
    /// How the argument crosses the call: by value or by address; see [`ParamPassing`].
    ///
    /// Written by `hir_passes::param_passing`. Not persisted: it is decided again from the
    /// signature and the body.
    #[serde(skip)]
    pub passing: ParamPassing,
    /// Whether the parameter needs a stack slot; see [`SlotClass`]. Written by the
    /// `slot_class` pass.
    pub slot_class: SlotClass,
    /// The LLVM attributes the parameter carries; see [`ParamAbiAttrs`]. Written by
    /// `hir_analyses::param_abi_attrs`: from the type for `nonnull` and `noundef`, from
    /// `@noalias` or a lone `own` pointer for `noalias`.
    pub abi_attrs: ParamAbiAttrs,
}

/// One local binding introduced inside a function body.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct HirLocal {
    pub id: LocalId,
    pub name: String,
    pub ty: HirType,
    pub span: Span,
    /// Whether the local needs a stack slot; see [`SlotClass`].
    ///
    /// Written by the `slot_class` pass. A local nothing stores over and whose address nobody
    /// takes is `Direct`: it is its initialiser's SSA value, with no slot.
    pub slot_class: SlotClass,
    /// Whether the local owns a string a native function returned, which codegen frees at the
    /// function's exits. Written by `hir_analyses::ffi_string_ownership`.
    #[serde(default)]
    pub owns_ffi_string: bool,
    /// Whether the frame reclaims this container and everything it owns, so no destructor runs
    /// at the end of its scope.
    ///
    /// The destructor would free each child, and these children are stack slots: it is all of
    /// them or none. Written by `hir_passes::escape::owned_stack`, read by `drop_insertion`.
    #[serde(default)]
    pub frame_reclaims_owned_graph: bool,
    /// The constant `N` of the `T[N]`, `T[N](v)` or `new T[N]` that declared the local.
    ///
    /// It is the count of the **first** buffer the local held. Read it through
    /// `axle_sema_facts::place::counts::BufferCounts`, which refuses it once the local is bound
    /// again. Written at lowering, through [`Self::set_static_buf_count`].
    pub static_buf_count: Option<u64>,
    /// Whether a load of the local gives a pointer that is never null, for `!nonnull`.
    ///
    /// A bare read of a local has no node to carry the fact, as `HirFieldExpr::load_attrs` does
    /// for a field. Written by `hir_analyses::load_abi_attrs`.
    pub load_nonnull: bool,
    /// Whether the local can hold a null although its type says otherwise: a `Shared<T>` read
    /// from a slot of `new Shared<T>[n]` nobody wrote.
    ///
    /// Written by `hir_passes::local_nullability`, read through
    /// [`crate::expr::HirExpr::operand_nullability_with`]. The default costs a guard; a wrong
    /// `NonNull` would cost a fault.
    #[serde(default)]
    pub nullability: PointerNullability,
    /// Whether the local needs no count of its own: `let alias = cur;`, where `cur` outlives
    /// `alias` and `alias` is only read through.
    ///
    /// The retain and the release go together. Dropping only one moves the count by one, so the
    /// two passes that would write them read this one answer: `hir_passes::refcount_balance`,
    /// which also writes it, and `drop_insertion`.
    #[serde(default)]
    pub refcount_pair_is_net_zero: bool,
    /// Whether this `match` binder took the payload out of its enum, and releases it.
    ///
    /// The binder is a copy of the enum's slot, and the enum releases what its slot holds. So
    /// codegen clears the slot when the arm starts, and `drop_insertion` releases the binder at
    /// the end of the arm. Written by `hir_passes::payload_binder_move`.
    #[serde(default)]
    pub binder_owns_payload: bool,
    /// Whether a `match` arm took the payload of this enum ([`Self::binder_owns_payload`]).
    ///
    /// The slot is cleared, so the enum's own release is safe, but its value is gone:
    /// `hir_checks::ownership::flow` refuses any later read. Written by
    /// `hir_passes::payload_binder_move`.
    #[serde(default)]
    pub payload_moved_out: bool,
    /// What the compiler minted the local for; see [`LocalRole`]. The default is a binding the
    /// author wrote.
    ///
    /// Written by whoever mints the local. Not persisted: without it a later build leaks at
    /// worst, since the role only grants exemptions.
    #[serde(skip)]
    pub role: LocalRole,
    /// Whether every task launched on the local's value is awaited before the body returns; see
    /// [`LaunchJoins`].
    ///
    /// Written by `hir_passes::escape::handover::joined_tasks`. `drop_insertion` reads it before
    /// it releases a value a task could still use, and `machine_lowering` before it leaves that
    /// value out of the frame's teardown. Not persisted: the default costs a leak, never a
    /// release under a live task.
    #[serde(skip)]
    pub launch_joins: LaunchJoins,
}

/// The offset `Span::is_synthetic` reads as "no source position".
const UNANCHORED_OFFSET: u32 = u32::MAX;

/// The span of a local built without one: a diagnostic that prints it says so, instead of
/// pointing at a byte of the source.
const UNANCHORED_LOCAL_SPAN: Span = Span::RuntimeSynth {
    function: SourceSpan::new(SourceId::ANONYMOUS, UNANCHORED_OFFSET, UNANCHORED_OFFSET),
};

/// The base of a struct-update literal. Production code names `span:` before it; only a
/// fixture that reaches no diagnostic keeps the unanchored one.
impl Default for HirLocal {
    fn default() -> Self {
        Self {
            id: LocalId::new(0),
            name: String::new(),
            ty: HirType::default(),
            span: UNANCHORED_LOCAL_SPAN,
            slot_class: SlotClass::default(),
            owns_ffi_string: false,
            frame_reclaims_owned_graph: false,
            static_buf_count: None,
            load_nonnull: false,
            nullability: PointerNullability::default(),
            refcount_pair_is_net_zero: false,
            binder_owns_payload: false,
            payload_moved_out: false,
            role: LocalRole::default(),
            launch_joins: LaunchJoins::default(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_default_local_span_is_synthetic_and_not_a_source_byte() {
        let span = HirLocal::default().span;
        assert!(
            span.is_synthetic(),
            "an unanchored local must read as synthetic"
        );
        assert!(!span.is_source(), "and must not point at a source byte");
    }

    /// A parameter that has not been stamped moves nothing into a container,
    /// so the E0501 consume site never fires on an unexamined argument.
    #[test]
    fn test_default_container_move_consumes_nothing() {
        assert_eq!(ContainerMove::default(), ContainerMove::None);
    }

    /// The conservative storage class is the entry-block alloca: an un-run
    /// `slot_class` pass keeps a binding addressable rather than register-only.
    #[test]
    fn test_default_slot_class_is_alloca() {
        assert_eq!(SlotClass::default(), SlotClass::Alloca);
    }

    /// No LLVM attribute is asserted on a parameter nobody has analysed, so a
    /// missed pass costs an optimisation and never a wrong `nonnull` or `noalias`.
    #[test]
    fn test_default_param_abi_attrs_assert_no_attribute() {
        let attrs = ParamAbiAttrs::default();
        assert!(!attrs.nonnull);
        assert!(!attrs.noundef);
        assert!(!attrs.noalias);
        assert!(!attrs.readonly);
        assert!(!attrs.nocapture);
        assert!(!attrs.writeonly);
        assert_eq!(attrs.window, None);
    }

    /// A freshly built local carries no stamp: no FFI-string free, no frame
    /// reclaim, no net-zero refcount pair, no payload handover.
    #[test]
    fn test_default_local_carries_no_stamped_fact() {
        let local = HirLocal::default();
        assert_eq!(local.slot_class, SlotClass::Alloca);
        assert!(!local.owns_ffi_string);
        assert!(!local.frame_reclaims_owned_graph);
        assert!(!local.load_nonnull);
        assert!(!local.refcount_pair_is_net_zero);
        assert!(!local.binder_owns_payload);
        assert!(!local.payload_moved_out);
        assert_eq!(local.static_buf_count, None);
    }

    /// The declaring initialiser's count reaches the local through its door.
    #[test]
    fn test_set_static_buf_count_records_the_declared_count() {
        const DECLARED_COUNT: u64 = 64;
        let mut local = HirLocal::default();
        local.set_static_buf_count(Some(DECLARED_COUNT));
        assert_eq!(local.static_buf_count, Some(DECLARED_COUNT));
    }
}

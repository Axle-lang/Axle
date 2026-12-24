//! Parameter / local binding types — [`HirParameter`], [`HirLocal`],
//! [`SlotClass`], [`ParamAbiAttrs`]. These describe **how a binding
//! lives** (SSA register vs. entry-block alloca) and **what LLVM
//! attributes are stamped on it** (nonnull, noundef).
//!
//! The actual decisions are made by sema passes; codegen consumes the
//! annotated fields without re-deriving them.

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
    /// Whether passing an argument here moves it into a move-in owned
    /// container slot (consuming the source).
    ///
    /// Stamped by the reclaim rewrite, read only by the E0501 consume site. See
    /// [`ContainerMove`].
    #[serde(default)]
    pub container_move: ContainerMove,
    /// The refcount calling convention for a strong-refcounted `Shared<T>`
    /// argument — `Consumes` (the sound default: the callee may co-own it) or
    /// `Borrows` (proven non-retaining + caller-dominated, so the net-zero
    /// refcount pair is elided).
    ///
    /// Stamped by `hir_passes::param_rc_convention`, read by `refcount_balance`
    /// alone: codegen transcribes the count operations sema emitted. See
    /// [`ParamRcConvention`].
    #[serde(default)]
    pub rc_convention: ParamRcConvention,
    /// What the body does with the argument past the call, for a declaration
    /// whose body lives in another build; see [`BodyKeep`]. Stamped by the
    /// stdlib synthesis from the export, read by the parameter retention
    /// table. Not persisted: a carried generic body is analysed where it lands.
    #[serde(skip)]
    pub body_keep: BodyKeep,
    /// Whether the argument can be null its type denies: `NonNull` when every
    /// call site hands a value its frame proves, stamped by
    /// `hir_passes::local_nullability` and read wherever a local's stamp is.
    ///
    /// Not persisted — it is a proof over one program's call sites, and the
    /// `MaybeNull` default withholds it until a compilation makes it.
    #[serde(skip)]
    pub nullability: PointerNullability,
    /// Whether every caller hands an `own` array a buffer whose element
    /// objects it alone held; see [`CallerElements`]. Not persisted — a proof
    /// over one program's call sites.
    #[serde(skip)]
    pub caller_elements: CallerElements,
    /// How the argument crosses the call boundary; see [`ParamPassing`]. Not
    /// persisted: decided from the signature and, for a struct the body only
    /// reads, from the body, through `set_passing`'s one writer.
    #[serde(skip)]
    pub passing: ParamPassing,
    /// Storage class decided by sema's `slot_class` pass.
    /// See [`SlotClass`].
    pub slot_class: SlotClass,
    /// LLVM-ABI parameter attribute summary. All three booleans are
    /// stamped by sema's `hir_analyses::param_abi_attrs::run`: `nonnull` /
    /// `noundef` from the type, `noalias` from the OR of the source
    /// `@noalias` annotation and the structural lone-`own`-pointer
    /// rule. Codegen reads these fields and applies the matching LLVM
    /// param attributes without re-deriving them — "codegen reads,
    /// sema decides".
    pub abi_attrs: ParamAbiAttrs,
}

/// One local binding introduced inside a function body.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct HirLocal {
    pub id: LocalId,
    pub name: String,
    pub ty: HirType,
    pub span: Span,
    /// Storage class decided by sema's `slot_class::run` pass. The pass
    /// downgrades locals from the default `Alloca` to `Direct` when their body
    /// has no `Assign` / `Compound` / `IncDec` targeting them and no `&local`
    /// operator anywhere in the function body. A `Direct` local holds the
    /// init's SSA value straight in `EmitState::locals` — codegen skips the
    /// `alloca`/`store`/`load` chain that mem2reg would have collapsed at
    /// `-O1+`, mirroring the existing [`HirParameter::slot_class`] behaviour
    /// for read-only params.
    pub slot_class: SlotClass,
    /// `true` when this local owns an `AxleString` returned from a
    /// `#[axle_native]` shim. Codegen emits `axle_string_free` at
    /// function exit. Populated by
    /// `hir_analyses::ffi_string_ownership::compute`.
    #[serde(default)]
    pub owns_ffi_string: bool,
    /// `true` when this binding is an inlined container whose whole owned
    /// graph was promoted off the heap, so the **frame** reclaims it and no
    /// scope-exit destructor is owed.
    ///
    /// Its synthesised destructor would `libc::free` each child, and the
    /// children are stack slots — freeing a frame address corrupts it. The
    /// elision is therefore all-or-nothing, and it is a fact about *this
    /// binding*, which is why it rides here rather than in a program-level set
    /// keyed on `(FunctionId, LocalId)`: such a set loses its entry the moment
    /// a pass re-materialises the node, and a lookup that misses reads exactly
    /// like a container that was never elided — a destructor that runs over
    /// stack children. Stamped by `hir_passes::escape::owned_stack`, read by
    /// `drop_insertion::walk::for_function`.
    #[serde(default)]
    pub frame_reclaims_owned_graph: bool,
    /// `Some(N)` when the local was **declared** by a `T[N]` /
    /// `T[N](v)` / `new T[N]` expression with a constant `N`.
    /// Populated through [`Self::set_static_buf_count`] by
    /// `axle_sema_lowering::hir_builder::stmt::var_decl` at lowering time and
    /// never rewritten. `None` for dynamic / non-array initialisers.
    ///
    /// The count names the first buffer the local held, so it is not the
    /// local's length once the body re-binds it. It is read through
    /// `axle_sema_facts::place::counts::BufferCounts`, which refuses it for a
    /// re-bound local.
    pub static_buf_count: Option<u64>,
    /// `true` when a load of this local materialises a statically
    /// non-null pointer (`HeapOwned` / `HeapShared` / `Borrow` /
    /// `ArenaRef`, never `Nullable<T>`). Codegen reads this to stamp
    /// `!nonnull` on the local-load instruction instead of re-deriving
    /// from the type. The bare `Local(id)` read carries no access-node
    /// payload, so the fact lives on the binding. Populated by
    /// `hir_analyses::load_abi_attrs` (mirror of the field-load
    /// `HirFieldExpr.load_attrs.nonnull`).
    pub load_nonnull: bool,
    /// Whether the binding can hold a null its type denies: a `Shared<T>`
    /// local bound from an unwritten `new Shared<T>[n]` slot needs the
    /// refcount null guard and must not load with `!nonnull`. Stamped by
    /// `hir_passes::local_nullability`, read through
    /// [`crate::expr::HirExpr::operand_nullability_with`]; the `MaybeNull` default costs
    /// a guard where a wrong `NonNull` would cost a fault.
    #[serde(default)]
    pub nullability: PointerNullability,
    /// `true` when this binding's strong-refcount pair is **net-zero**: it
    /// aliases a `Shared<T>` binding declared in an enclosing scope, and every
    /// use of it is a projection receiver — so nothing can hand its share on.
    ///
    /// The source outlives it, so the object's count can never reach zero while
    /// it is live, and a read hands nothing on, so neither the retain
    /// `refcount_balance` would prepend nor the release `drop_insertion` would
    /// append is due. Dropping both halves is the point: the pair is the whole
    /// of what `let alias = cur;` costs, and leaving one behind moves the count
    /// by one.
    ///
    /// A fact about *this* binding, for the same reason
    /// [`Self::frame_reclaims_owned_graph`] is one: the two consumers are
    /// different passes, and `drop_insertion` folds a first store into a
    /// declaration before it walks, so a set recomputed on each side would see
    /// two different bodies and come apart. Stamped by
    /// `hir_passes::refcount_balance`, read by it and by
    /// `drop_insertion::walk::decl`.
    #[serde(default)]
    pub refcount_pair_is_net_zero: bool,
    /// `true` when this local is a `match` enum-payload binder whose value was
    /// **moved out of the scrutinee's inline union**: the arm hands the payload
    /// to a new owner, so the binder — not the scrutinee — is the payload's
    /// releaser once the arm is entered.
    ///
    /// The binder alloca is a copy of a union slot, and the scrutinee's
    /// tag-keyed `DropEnumPayload` still releases that slot at scope exit. Two
    /// owners, one allocation. The stamp is how sema states the fix: codegen
    /// clears the union slot when the arm body starts, so the enum's teardown
    /// finds null, and `drop_insertion` files the binder's own scope-exit
    /// release at the arm's end.
    ///
    /// A fact about *this* binding, not a program-level set keyed on
    /// `(FunctionId, LocalId)`: an inlined or re-materialised body carries it
    /// with the local it belongs to. Stamped by
    /// `hir_passes::payload_binder_move`, read by `drop_insertion` and by
    /// codegen's match lowering.
    #[serde(default)]
    pub binder_owns_payload: bool,
    /// `true` when this enum local's payload has been **moved out by a `match`
    /// binder**: some arm took the union field, so the slot behind the value's
    /// tag is cleared and the enum is only partially alive afterwards.
    ///
    /// A second `match` over it would bind the cleared slot — a pointer the
    /// binder's new owner already released — and passing the value on copies
    /// that same cleared slot. The ownership flow refuses any later read of a
    /// local carrying this stamp; the enum's own tag-keyed teardown stays
    /// correct because it reads the null.
    ///
    /// Stamped by `hir_passes::payload_binder_move`, read by
    /// `hir_checks::ownership::flow`, which refuses every later read of the
    /// local. Codegen clears the slot from the binder's own stamp
    /// ([`Self::binder_owns_payload`]).
    #[serde(default)]
    pub payload_moved_out: bool,
    /// What the compiler minted this local for, when it is not a binding the
    /// author wrote; see [`LocalRole`]. Stamped by the synthesiser that mints the
    /// local, through [`Self::set_role`].
    ///
    /// Not persisted: it is read by the whole-program proofs of the build that
    /// synthesised the local, and the default role withholds an exemption, so a
    /// local that reaches a later build without it costs a leak, never a double
    /// release.
    #[serde(skip)]
    pub role: LocalRole,
    /// Whether every task launched on a value this local holds is awaited
    /// before the body returns; see [`LaunchJoins`]. Stamped by
    /// `hir_passes::escape::handover::joined_tasks` through
    /// [`Self::set_launch_joins`]. `drop_insertion` reads it to release the value
    /// a reassignment displaces and to close a stdlib handle behind the awaits;
    /// `machine_lowering`, to keep the value out of the frame's teardown.
    ///
    /// Not persisted: the proof is over one body, and the default withholds the
    /// release, so a local that reaches a later build without it costs a leak,
    /// never a release under a live task.
    #[serde(skip)]
    pub launch_joins: LaunchJoins,
}

/// Offset that marks a span as carrying no source position; `Span`'s display
/// and `is_synthetic` read it as "synthetic".
const UNANCHORED_OFFSET: u32 = u32::MAX;

/// Span of a local built without a source anchor: a runtime-synthesised node
/// whose position is the synthetic marker, so a diagnostic printing it says so
/// instead of pointing at a byte.
const UNANCHORED_LOCAL_SPAN: Span = Span::RuntimeSynth {
    function: SourceSpan::new(SourceId::ANONYMOUS, UNANCHORED_OFFSET, UNANCHORED_OFFSET),
};

/// Base of a struct-update literal. `span` has no meaningful default, so a
/// production literal names `span:` before `..HirLocal::default()`; a fixture
/// that never reaches a diagnostic leaves the unanchored span.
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

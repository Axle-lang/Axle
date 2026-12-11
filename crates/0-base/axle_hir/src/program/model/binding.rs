//! Parameter / local binding types — [`HirParameter`], [`HirLocal`],
//! [`SlotClass`], [`ParamAbiAttrs`]. These describe **how a binding
//! lives** (SSA register vs. entry-block alloca) and **what LLVM
//! attributes are stamped on it** (nonnull, noundef).
//!
//! The actual decisions are made by sema passes; codegen consumes the
//! annotated fields without re-deriving them.

use axle_common::OwnershipKind;
use axle_diagnostics::{SourceId, SourceSpan, Span};

use super::body_keep::BodyKeep;
use super::caller_elements::CallerElements;
use super::param_passing::ParamPassing;
pub use super::param_rc_convention::ParamRcConvention;
use crate::ids::{LocalId, ParamId};
use crate::ty::{HirType, SlotWindow};
use crate::verdict::PointerNullability;

/// Storage class for a parameter — picked by sema's
/// `slot_class` pass and consumed by codegen's
/// `bind_parameters`. `Direct` keeps the LLVM SSA value on the
/// register/argument; `Alloca` materialises an entry-block alloca
/// so the binding survives mutation or has its address taken.
///
/// Default is `Alloca` (conservative): a HIR built without the
/// annotate pass — ad-hoc test code, hand-rolled fixtures —
/// produces correct (if unoptimised) LLVM. Sema downgrades to
/// `Direct` only after proving the param is read-only and not
/// `&param`-taken.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum SlotClass {
    /// Read-only, non-address-taken — keep on the register.
    Direct,
    /// Mutated or `&`-taken — needs a real entry-block alloca.
    #[default]
    Alloca,
}

/// Whether a call **moves** its matching argument into a container slot
/// the callee owns move-in (a collection mutator storing an owned
/// `string` / owned class element), consuming the source binding.
///
/// Orthogonal to [`OwnershipKind::Owned`] on purpose: promoting a collection
/// parameter to `own` would perturb `moved_out::collect_moved_out` and
/// `ffi_string_ownership`, which key off `Owned` for their own dispositions.
///
/// This bare signal is stamped by the per-instantiation reclaim rewrite and
/// read by two consumers: the E0501 consume site
/// (`hir_checks::ownership::flow::transfers`), which transitions the
/// argument to `Consumed` so a later read fires `use_after_consume`; and the
/// escape / stack-promotion pass
/// (`axle_hir_facts::ownership::retention::OwnershipFacts::moves_into_container`),
/// which keeps a `HeapAlloc` moved into the slot heap-resident so each stored
/// element is a distinct allocation. A two-variant enum, not a `bool`
/// (CONV-015).
///
/// Stamped for move-in dispositions — an owned `string` (freed per-slot at
/// teardown) and an owned-class element (consumed so the moved-in instance is
/// not stack-promoted) — **never** a co-owned `Shared<U>` element, whose
/// store inc's the source (the caller keeps its reference), so consuming it
/// would break co-ownership.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum ContainerMove {
    /// The argument is not moved into an owned container slot.
    #[default]
    None,
    /// The argument is moved into a move-in owned container slot — the
    /// source binding is consumed at the call site.
    Consumes,
}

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
    /// persisted: recomputed from the signature by `set_passing`'s one writer.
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

/// LLVM-ABI parameter attribute summary. Sema computes the values
/// from the type + ownership rules and stamps them on every
/// `HirParameter`; codegen lowers the booleans directly to LLVM
/// attributes (`nonnull`, `noundef`, …).
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ParamAbiAttrs {
    /// LLVM `nonnull` — the parameter's pointer value is
    /// guaranteed non-null at every call site. True for the
    /// owning / borrow pointer types (`HeapOwned`, `HeapShared`,
    /// `Borrow`, `ArenaRef`) that Axle rules out a null on.
    pub nonnull: bool,
    /// LLVM `noundef` — the parameter is always a fully
    /// initialised value (no `uninitialized` / `poison`).
    /// Axle's `let x : T = …` form requires an initialiser, so
    /// every parameter qualifies.
    pub noundef: bool,
    /// LLVM `noalias` (C's `restrict`) — this pointer parameter does
    /// not overlap any other the function accesses. Decided wholly by
    /// `param_abi_attrs::run`, OR-ing two sound sources: the source
    /// `@noalias` annotation (the author takes responsibility) and the
    /// structural rule that a lone `own<T>` pointer parameter has no
    /// sibling pointer to alias. A function with two or more pointer
    /// parameters gets no structural `noalias` (Axle does not reject
    /// mutable aliasing). Codegen applies the attribute only on
    /// pointer-shaped slots.
    pub noalias: bool,
    /// LLVM `readonly` — the function never writes to memory **through
    /// this pointer argument**. Stamped by sema's
    /// `hir_analyses::param_ref_attrs::run` only when a writes-through walk
    /// proves the body contains no write lvalue rooted at the parameter
    /// (`p.f = …`, `p[i] = …`, `*p = …`, `p.f++`, an `ArrayFill`/`Copy`
    /// into `p`) **and** the parameter's pointer never escapes (never
    /// passed to a call, stored, returned, or address-taken — an escaped
    /// copy could be written through an alias).
    ///
    /// Conservative by construction: any use it cannot prove read-only leaves
    /// the bit `false`.
    ///
    /// Never derived from [`OwnershipKind::Borrowed`], which is not enforced
    /// read-only — `self` is `Borrowed` yet a method writes `this.field`.
    /// Codegen applies it only on pointer-shaped slots.
    #[serde(default)]
    pub readonly: bool,
    /// LLVM `nocapture` — the function does not capture this pointer
    /// argument (no copy of it outlives the call). Stamped by
    /// `hir_analyses::param_ref_attrs::run` only when the parameter's pointer
    /// provably does not escape (never returned, thrown, stored into
    /// memory / an aggregate, passed to a call, spawned, captured by a
    /// closure, or address-taken) **and** its type is an escapable-ref
    /// shape (`HeapOwned` / `HeapShared` / `HeapWeak` / `Borrow` /
    /// `ArenaRef` / `User` / their `Nullable`).
    ///
    /// `Array` / `Function` / `Future` / `Ptr` are excluded — the attribute
    /// would misstate their capture semantics. Conservative: any unmodelled
    /// escape route leaves the bit `false`. Codegen applies it only on
    /// pointer-shaped slots.
    #[serde(default)]
    pub nocapture: bool,
    /// LLVM `writeonly` — the function writes through this pointer
    /// argument but never reads its pointee. Stamped by
    /// `hir_analyses::param_ref_attrs::run` only when the body writes through
    /// the parameter (a write lvalue rooted at it), performs **no** read
    /// of its pointee (no read `Field`/`Index`/`Deref`/`TupleAccess`
    /// receiver, no read-modify-write, no `ArrayCopy` / `ArrayMove`
    /// source, no deep-projection write that could load an
    /// intermediate pointer),
    /// **and** the pointer never escapes. A dynamic array `T[]` is
    /// excluded outright: codegen's bounds guard loads the length header
    /// through the pointer, a read the HIR never carries. Mutually
    /// exclusive with `readonly`. Conservative: any unmodelled read leaves
    /// the bit `false`. Codegen applies it only on pointer-shaped slots.
    #[serde(default)]
    pub writeonly: bool,
    /// The window every call hands this integer parameter, when sema proved that
    /// every caller was held to it: the argument is stored through the window
    /// check at each call this program emits, and no caller outside the program
    /// can reach the function. Codegen lowers it to LLVM `range`.
    ///
    /// Stamped through [`HirParameter::set_entry_window`] by
    /// `hir_analyses::window_claims` alone, after `address_taken`. `None` states
    /// nothing, the direction that costs an optimisation and never a poison
    /// value: the attribute is a promise about *every* caller, so one that cannot
    /// be shown to be checked withholds it.
    ///
    /// Not persisted: it rests on the address-taken set of one compilation.
    #[serde(skip)]
    pub window: Option<SlotWindow>,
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
    /// Populated by `axle_sema_lowering::hir_builder::stmt::var_decl` at
    /// lowering time and never rewritten. `None` for dynamic / non-array
    /// initialisers.
    ///
    /// The count names the first buffer the local held, so it is not the
    /// local's length once the body re-binds it. It is read through
    /// `axle_hir_facts::place::counts::BufferCounts`, which refuses it for a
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
    /// [`crate::HirExpr::operand_nullability_with`]; the `MaybeNull` default costs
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
    /// [`Self::set_launch_joins`], read by `drop_insertion`, which releases the
    /// value a reassignment displaces only when it reads the proof.
    ///
    /// Not persisted: the proof is over one body, and the default withholds the
    /// release, so a local that reaches a later build without it costs a leak,
    /// never a release under a live task.
    #[serde(skip)]
    pub launch_joins: LaunchJoins,
}

/// Whether the tasks launched on a local are joined by the frame that launched them.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum LaunchJoins {
    /// Nothing proves it: a task may still read a value the local held when the
    /// frame moves on, so no scope releases that value.
    #[default]
    Unproven,
    /// Every launch that reads the local is a pooled task that only borrows its
    /// arguments, and a plain `await` of its future runs on every path to a
    /// normal exit. A path that raises is not covered.
    AwaitedAtEveryNormalExit,
}

/// The part a compiler-minted local plays, when it is not an author's binding.
///
/// A property of the binding rather than a convention of its spelling: a proof
/// that needs to tell the minted copy from a user's `let` reads this, and a
/// user's identifier can never collide with it.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum LocalRole {
    /// A binding the author wrote, or any minted local no proof treats apart.
    #[default]
    Binding,
    /// The copy a synthesised destructor binds to the value of an enum field so
    /// the tag-keyed payload release has a local to read. That copy is the
    /// field's release, not a second holder of the payload.
    FieldReleaseCopy,
    /// A drop flag every set of which marks the guarded value leaving its names
    /// at the statement that follows: a move into a callee, a `drop`. A cleared
    /// flag means the names still hold the value; a set one, that none does.
    DepartureFlag,
    /// Any other drop flag: some set says a name holds a value it does not own,
    /// or is written ahead of the statement the value leaves at.
    DropFlag,
    /// The index a `for (v of arr)` desugar walks the array with. Its loop's
    /// end is the length of the array the element read follows, so the end is
    /// read with that array at each test and never fixed at entry: a body that
    /// rebinds the array would otherwise run the element read past its end.
    ArrayWalkIndex,
    /// The binding an `own` parameter is read through when the body hands it
    /// on along some paths only, each time through a door a drop flag can
    /// mark. It is written before `drop_insertion` plans its flags, so the
    /// plan reads the storage the caller transferred as owned storage this
    /// binding releases, and flags it as it flags any other local.
    TransferredParam,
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
}

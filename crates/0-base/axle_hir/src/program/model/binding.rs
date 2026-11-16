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
use super::param_passing::ParamPassing;
pub use super::param_rc_convention::ParamRcConvention;
use crate::ids::{LocalId, MethodId, ParamId};
use crate::ty::HirType;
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
    /// and the codegen refcount emitter. See [`ParamRcConvention`].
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
    /// `Some(N)` when the local was initialised by a `T[N]` /
    /// `T[N](v)` / `new T[N]` expression with a constant `N`.
    /// Codegen uses this to emit typed `[N x T]` GEPs that preserve
    /// the static size info for LLVM's SCEV / IndVarSimplify.
    /// Populated by `axle_sema::hir_builder::stmt::var_decl` at
    /// lowering time. `None` for dynamic / non-array initialisers.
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
    /// [`PointerNullability::of_operand_with`]; the `MaybeNull` default costs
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
        }
    }
}

/// The part a method plays in a keyed container's lookup-then-update, as the
/// method's author declared it with `@upsert("…")`.
///
/// **The compiler knows these five roles and no method names.** A container
/// that declares all five earns the fusion in `hir_passes::upsert_idiom`,
/// whether it is the stdlib's `HashMap`, a user's own open-addressed table, or
/// something not yet written; a container that declares none is untouched. The
/// vocabulary is the language's, the spellings are the library's — which is why
/// renaming `getOrDefault` breaks nothing and deleting its annotation only
/// costs a probe.
///
/// The role is a *claim about behaviour*, and the fusion is sound only if it
/// holds. Each variant states what its method must do.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
pub enum UpsertRole {
    /// `(key, default) : V` — probe, then answer the stored value or `default`.
    /// **Mutates nothing.**
    Lookup,
    /// `(key, value)` — probe, then store, taking ownership of `key` as needed.
    /// May grow the container, so it may invalidate every slot.
    Insert,
    /// `(key) : i64` — the probe alone: the slot holding `key`, or a negative
    /// answer when it is absent. **Mutates nothing**, and its answer must name
    /// the same slot [`Self::Lookup`] would have read.
    Probe,
    /// `(slot, default) : V` — the value at `slot`, or `default` when the slot
    /// is negative. **No probe**, so the answer must not depend on the key.
    SlotRead,
    /// `(slot, value)` — store `value` at `slot`. **No probe, and no insert**,
    /// therefore no growth and no rehash: that is what keeps a slot obtained
    /// from [`Self::Probe`] valid across it.
    SlotWrite,
}

impl UpsertRole {
    /// The role a `@upsert("…")` argument names, or `None` for a word this
    /// vocabulary does not contain.
    ///
    /// The single decoding point: the words are the language's surface for the
    /// variants, so nothing else may spell them.
    pub fn from_word(word: &str) -> Option<Self> {
        match word {
            "lookup" => Some(Self::Lookup),
            "insert" => Some(Self::Insert),
            "probe" => Some(Self::Probe),
            "slot_read" => Some(Self::SlotRead),
            "slot_write" => Some(Self::SlotWrite),
            _ => None,
        }
    }
}

/// The five roles resolved against one container type's method table.
///
/// [`MethodId`] rather than [`FunctionId`](crate::ids::FunctionId) because both
/// jobs want the slot: a `HirCallTarget::Method` names one, so the pair is
/// recognised by comparing slots and the replacement is emitted from them. A
/// `FunctionId` would have to be resolved on the way in and resolved back on
/// the way out, for nothing.
///
/// Two are matched — a [`UpsertRole::Lookup`] call followed by an
/// [`UpsertRole::Insert`] call is the pair the pass rewrites — and three are
/// emitted. Held together because a partial set is unusable: the rewrite needs
/// all three emit targets, and recognising the pair without them would find
/// work it cannot do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MapUpsertOps {
    /// The [`UpsertRole::Lookup`] method.
    pub lookup: MethodId,
    /// The [`UpsertRole::Insert`] method.
    pub update: MethodId,
    /// The [`UpsertRole::Probe`] method.
    pub locate: MethodId,
    /// The [`UpsertRole::SlotRead`] method.
    pub value_at: MethodId,
    /// The [`UpsertRole::SlotWrite`] method.
    pub set_value_at: MethodId,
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

    /// Each `@upsert` word names exactly one role. A swapped arm would fuse a
    /// lookup into a store, so every word is pinned to its own variant.
    #[test]
    fn test_upsert_role_from_word_decodes_each_word_to_its_role() {
        assert_eq!(UpsertRole::from_word("lookup"), Some(UpsertRole::Lookup));
        assert_eq!(UpsertRole::from_word("insert"), Some(UpsertRole::Insert));
        assert_eq!(UpsertRole::from_word("probe"), Some(UpsertRole::Probe));
        assert_eq!(
            UpsertRole::from_word("slot_read"),
            Some(UpsertRole::SlotRead)
        );
        assert_eq!(
            UpsertRole::from_word("slot_write"),
            Some(UpsertRole::SlotWrite)
        );
    }

    /// The words are matched whole and exactly: a near miss, a hyphenated form
    /// or a method's own camel-case spelling is no role, so the container is
    /// left alone rather than fused on a guess.
    #[test]
    fn test_upsert_role_from_word_refuses_a_near_miss_and_a_method_name() {
        assert_eq!(UpsertRole::from_word("Lookup"), None);
        assert_eq!(UpsertRole::from_word("lookups"), None);
        assert_eq!(UpsertRole::from_word("slot-read"), None);
        assert_eq!(UpsertRole::from_word("getOrDefault"), None);
        assert_eq!(UpsertRole::from_word(""), None);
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

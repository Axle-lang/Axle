//! Parameter / local binding types — `HirParameter`, `HirLocal`,
//! `SlotClass`, `ParamAbiAttrs`. These describe **how a binding
//! lives** (SSA register vs. entry-block alloca) and **what LLVM
//! attributes are stamped on it** (nonnull, noundef). The actual
//! decisions are made by sema passes; codegen consumes the
//! annotated fields without re-deriving them.

use crate::ids::{LocalId, ParamId};
use crate::ty::HirType;
use axle_common::OwnershipKind;
use axle_diagnostics::Span;

/// Storage class for a parameter — picked by sema's
/// `slot_class_annotate` pass and consumed by codegen's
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
/// parameter to `own` would perturb `drop_insertion::collect_moved_out` and
/// `ffi_string_ownership`, which key off `Owned` for their own dispositions.
/// This bare signal is stamped by the per-instantiation reclaim rewrite and
/// read by two consumers: the E0501 consume site
/// (`hir_checks::ownership::flow::diagnostics`), which transitions the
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

/// The per-parameter refcount calling convention for a strong-refcounted
/// `Shared<T>` (`HeapShared` / `Nullable<HeapShared>`) argument — whether the
/// callee **retains** its argument (co-owns it past return) or merely
/// **borrows** it for the duration of the call.
///
/// The default is [`Consumes`](ParamRcConvention::Consumes): a callee is
/// assumed to take co-ownership (store the reference into a field / element,
/// return it, spawn it, …), so the caller passes an owned reference and every
/// balancing `RefcountInc` the store side needs is emitted. This is the sound
/// floor — a HIR built without the stamping pass, or a param whose retention
/// cannot be ruled out, keeps `Consumes` and every refcount node stays in
/// place.
///
/// [`Borrows`](ParamRcConvention::Borrows) is a *downgrade* stamped by
/// `hir_passes::param_rc_convention` **only** when the callee provably never
/// retains the argument (it escapes through no channel — no field / element
/// store, return, throw, `spawn`, closure capture, `own ↔ Shared` transition,
/// address-of, or pass to a retaining callee) **and** every call site passes a
/// reference that dominates the call (a stable caller binding that outlives
/// it). Under those two proofs the callee's would-be inc-on-retain /
/// dec-on-owning-path is net-zero, so `refcount_balance` and the codegen
/// refcount emitter skip it on both sides. A wrong `Borrows` is a
/// use-after-free — the skipped dec frees a still-referenced block — so the
/// stamp is only ever applied on the proof, never on the absence of evidence.
/// A two-variant enum, not a `bool` (CONV-015).
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum ParamRcConvention {
    /// The callee may co-own the argument past return — the sound default.
    /// Every refcount node the retain / release accounting needs is emitted.
    #[default]
    Consumes,
    /// The callee provably borrows the argument for the call only, and both
    /// the non-retention and caller-dominance proofs held — the net-zero
    /// inc/dec pair is elided on both sides.
    Borrows,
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
    /// container slot (consuming the source). Stamped by the reclaim
    /// rewrite, read only by the E0501 consume site. See [`ContainerMove`].
    #[serde(default)]
    pub container_move: ContainerMove,
    /// The refcount calling convention for a strong-refcounted `Shared<T>`
    /// argument — `Consumes` (the sound default: the callee may co-own it) or
    /// `Borrows` (proven non-retaining + caller-dominated, so the net-zero
    /// refcount pair is elided). Stamped by `hir_passes::param_rc_convention`,
    /// read by `refcount_balance` and the codegen refcount emitter. See
    /// [`ParamRcConvention`].
    #[serde(default)]
    pub rc_convention: ParamRcConvention,
    /// Storage class decided by sema's `slot_class_annotate` pass.
    /// See [`SlotClass`].
    pub slot_class: SlotClass,
    /// LLVM-ABI parameter attribute summary. All three booleans are
    /// stamped by sema's `analysis::param_abi_attrs::run`: `nonnull` /
    /// `noundef` from the type, `noalias` from the OR of the source
    /// `@noalias` annotation and the structural lone-`own`-pointer
    /// rule. Codegen reads these fields and applies the matching LLVM
    /// param attributes without re-deriving them — "codegen reads,
    /// sema decides".
    pub abi_attrs: ParamAbiAttrs,
}

impl HirParameter {
    /// Build the implicit `self` parameter for an instance method
    /// on `class`. Uses [`ParamId::new(0)`] (always the first slot),
    /// the canonical `SELF_PARAM_NAME`, and `OwnershipKind::Borrowed`.
    /// Mirrors the spelling sema's HIR builder emits, so call sites
    /// that need the same shape (the preregister-signatures pass, the
    /// stdlib synthesiser, ad-hoc tests) reach for one constructor
    /// instead of redeclaring every field. The `ty` is the by-value
    /// `User(class)`; the emission sites that pass `self` as a pointer
    /// (instance-method / constructor / destructor bodies) use
    /// [`Self::self_ptr`] instead.
    pub fn self_param(class: crate::ids::TypeId, span: Span) -> Self {
        Self {
            id: ParamId::new(0),
            name: crate::naming::SELF_PARAM_NAME.to_string(),
            ty: HirType::User(class),
            ownership: OwnershipKind::Borrowed,
            span,
            ..Default::default()
        }
    }

    /// [`Self::self_param`] in its pointer shape —
    /// `HeapOwned<User(class)>`. The single source of the form every
    /// emitted instance-method / constructor / destructor body carries:
    /// the receiver crosses the ABI as a pointer and its field
    /// accesses GEP through it. The by-value [`Self::self_param`]
    /// remains only for the pre-registration placeholder (rewritten in
    /// pass 3) and for stdlib handle-class ctors, whose synthetic
    /// `self` is stripped from the native stub's signature.
    pub fn self_ptr(class: crate::ids::TypeId, span: Span) -> Self {
        Self {
            ty: HirType::HeapOwned(Box::new(HirType::User(class))),
            ..Self::self_param(class, span)
        }
    }

    /// A parameter carrying its identity, type and ownership, with every ABI
    /// attribute at the type-derived default (`param_abi_attrs::run` stamps
    /// the rest). Chain [`with_noalias`](Self::with_noalias) for the one
    /// attribute that comes from a source annotation rather than the type.
    pub fn new(
        id: ParamId,
        name: String,
        ty: HirType,
        ownership: OwnershipKind,
        span: Span,
    ) -> Self {
        Self {
            id,
            name,
            ty,
            ownership,
            span,
            ..Default::default()
        }
    }

    /// Carry the source `@noalias` annotation — the sole ABI attribute set
    /// from syntax, not derived from the type by `param_abi_attrs::run`.
    pub fn with_noalias(mut self, noalias: bool) -> Self {
        self.abi_attrs.noalias = noalias;
        self
    }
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
    /// `analysis::param_ref_attrs::run` only when a writes-through walk
    /// proves the body contains no write lvalue rooted at the parameter
    /// (`p.f = …`, `p[i] = …`, `*p = …`, `p.f++`, an `ArrayFill`/`Copy`
    /// into `p`) **and** the parameter's pointer never escapes (never
    /// passed to a call, stored, returned, or address-taken — an escaped
    /// copy could be written through an alias). Conservative by
    /// construction: any use it cannot prove read-only leaves the bit
    /// `false`. Never derived from `OwnershipKind::Borrowed`, which is
    /// not enforced read-only — `self` is `Borrowed` yet a method writes
    /// `this.field`. Codegen applies it only on pointer-shaped slots.
    #[serde(default)]
    pub readonly: bool,
    /// LLVM `nocapture` — the function does not capture this pointer
    /// argument (no copy of it outlives the call). Stamped by
    /// `analysis::param_ref_attrs::run` only when the parameter's pointer
    /// provably does not escape (never returned, thrown, stored into
    /// memory / an aggregate, passed to a call, spawned, captured by a
    /// closure, or address-taken) **and** its type is an escapable-ref
    /// shape (`HeapOwned` / `HeapShared` / `HeapWeak` / `Borrow` /
    /// `ArenaRef` / `User` / their `Nullable`). `Array` / `Function` /
    /// `Task` / `Future` / `Ptr` are excluded — the attribute would
    /// misstate their capture semantics. Conservative: any unmodelled
    /// escape route leaves the bit `false`. Codegen applies it only on
    /// pointer-shaped slots.
    #[serde(default)]
    pub nocapture: bool,
    /// LLVM `writeonly` — the function writes through this pointer
    /// argument but never reads its pointee. Stamped by
    /// `analysis::param_ref_attrs::run` only when the body writes through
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
    /// Storage class decided by sema's `slot_class::run` pass. The
    /// pass downgrades locals from the default `Alloca` to `Direct`
    /// when their body has no `Assign` / `Compound` / `IncDec`
    /// targeting them and no `&local` operator anywhere in the
    /// function body. A `Direct` local holds the init's SSA value
    /// straight in `EmitState::locals` — codegen skips the
    /// `alloca`/`store`/`load` chain that mem2reg would have
    /// collapsed at `-O1+`, mirroring the existing
    /// `HirParameter::slot_class` behaviour for read-only params.
    pub slot_class: SlotClass,
    /// `true` when this local owns an `AxleString` returned from a
    /// `#[axle_native]` shim. Codegen emits `axle_string_free` at
    /// function exit. Populated by
    /// `analysis::ffi_string_ownership::compute`.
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
    /// `drop_insertion::handle_decl`.
    #[serde(default)]
    pub frame_reclaims_owned_graph: bool,
    /// `Some(N)` when the local was initialised by a `T[N]` /
    /// `T[N](v)` / `malloc<T>(N)` expression with a constant `N`.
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
    /// `analysis::load_abi_attrs` (mirror of the field-load
    /// `HirFieldExpr.load_attrs.nonnull`).
    pub load_nonnull: bool,
}

impl Default for HirLocal {
    fn default() -> Self {
        Self {
            id: LocalId::new(0),
            name: String::new(),
            ty: HirType::default(),
            span: Span::dummy(),
            slot_class: SlotClass::default(),
            owns_ffi_string: false,
            frame_reclaims_owned_graph: false,
            static_buf_count: None,
            load_nonnull: false,
        }
    }
}

impl HirLocal {
    /// A binding with real `(id, name, ty, span)` and every analysis-phase
    /// field (`slot_class`, `owns_ffi_string`, `frame_reclaims_owned_graph`,
    /// `static_buf_count`, `load_nonnull`) at its `Default` — the shape every lowering site builds
    /// before the slot-class / ffi-string / static-buffer passes stamp the
    /// rest. Mirrors [`crate::HirParameter::new`].
    pub fn new(id: LocalId, name: String, ty: HirType, span: Span) -> Self {
        Self {
            id,
            name,
            ty,
            span,
            ..Default::default()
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
/// [`MethodId`](crate::ids::MethodId) rather than
/// [`FunctionId`](crate::ids::FunctionId) because both jobs want the slot: a
/// `HirCallTarget::Method` names one, so the pair is recognised by comparing
/// slots and the replacement is emitted from them. A `FunctionId` would have to
/// be resolved on the way in and resolved back on the way out, for nothing.
///
/// Two are matched — a [`UpsertRole::Lookup`] call followed by an
/// [`UpsertRole::Insert`] call is the pair the pass rewrites — and three are
/// emitted. Held together because a partial set is unusable: the rewrite needs
/// all three emit targets, and recognising the pair without them would find
/// work it cannot do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MapUpsertOps {
    /// The [`UpsertRole::Lookup`] method.
    pub lookup: crate::ids::MethodId,
    /// The [`UpsertRole::Insert`] method.
    pub update: crate::ids::MethodId,
    /// The [`UpsertRole::Probe`] method.
    pub locate: crate::ids::MethodId,
    /// The [`UpsertRole::SlotRead`] method.
    pub value_at: crate::ids::MethodId,
    /// The [`UpsertRole::SlotWrite`] method.
    pub set_value_at: crate::ids::MethodId,
}

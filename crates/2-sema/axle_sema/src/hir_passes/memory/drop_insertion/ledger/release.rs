//! What this pass files against the kernel's release ledger: the names that can
//! reach heap storage in one body, the release each backing owes, and the one door
//! a cleanup registration goes through.
//!
//! Entry: nothing is filed until a declaration reaches [`Walker::file_release`].
//! Exit: every backing carries **at most one** release, and the scope stack holds
//! exactly the bindings whose claim is still granted — so a cleanup emitted at
//! scope exit is the only release that backing gets.
//!
//! The scope stack is a *maintained* structure over the same fact — the ledger
//! reports a revoked filing rather than reaching into it — so every operation that
//! can revoke one ends in [`Walker::honour`], which takes the displaced name off
//! the stack. `Displaced` is `#[must_use]` so forgetting is a compile error:
//! without it `let b = a; drop b;` frees one buffer twice.
//!
//! [`ReleaseLedger`] states the collapse rule once: a release is filed against the
//! **backing**, aliases collapse onto it, and a second filing is refused rather
//! than created — one rule where a set per shape needed a pairwise collision rule
//! written in prose, one consultation short of correct the day a shape was added.
//! The names filed against and the reasons withheld under live in [`vocab`];
//! here is the release each backing owes and the one door it is filed through.
//!
//! A `HeapShared<T>` binding is deliberately **not** filed: its discipline is
//! exactly-*balanced*, not exactly-*once* — every alias keeps its own
//! `RefcountDec`, matched by the `RefcountInc` `refcount_balance` prepends — so a
//! ledger granting one release per backing would drop a dec an alias owes. It
//! registers directly and the ledger never sees it.

mod vocab;

pub(in super::super) use vocab::{Backed, FieldReader, Withheld};

use axle_hir::{HirExpr, HirExprKind, HirType, LocalId, TypeId};

use axle_sema_kernel::ownership::{Claim, Displaced, Origin};

use super::scope::ScopeSerial;
use crate::hir_analyses::alloc_routing::ArrayBufferDrop;
use crate::hir_passes::memory::drop_insertion::program::closure_env::ClosureEnvDrop;
use crate::hir_passes::memory::drop_insertion::program::collectors::{
    init_reads_projection, peel_to_backed, projection_field_key, PlaceRoot,
};
use crate::hir_passes::memory::drop_insertion::walk::walker::Walker;

/// The field a container's teardown releases, written out so a `free` of the
/// same storage can clear it.
///
/// Everything needed to *rebuild the place* — never to re-evaluate the
/// expression that reached it. The receiver is a root (`self`, a bare local),
/// so writing it back costs no side effect and duplicates no `HirNodeId`.
#[derive(Clone, Debug, PartialEq)]
pub(in super::super) struct ContainerSlot {
    /// `self` or the bare local the field hangs off.
    pub(in super::super) root: PlaceRoot,
    /// Flattened field index.
    pub(in super::super) index: u32,
    /// The class that declares the field — what an `HirLValue::Field` needs.
    pub(in super::super) origin: TypeId,
    /// The receiver's type, so the rebuilt root is typed.
    pub(in super::super) receiver_ty: HirType,
    /// The field's own type.
    pub(in super::super) field_ty: HirType,
}

/// The locals that read one container field before it was reassigned, with the
/// place itself.
///
/// Two questions about the same site, kept together because they are collected
/// at the same site: *which locals still reach the storage the field held* (so
/// a store to the field can hand it to one of them) and *how the place is
/// written* (so a `free` through any of those locals can clear it).
#[derive(Clone, Debug, Default)]
pub(in super::super) struct FieldReaders {
    /// `None` only for the default value; every recorded group has one.
    pub(super) slot: Option<ContainerSlot>,
    pub(in super::super) locals: Vec<FieldReader>,
}

/// How the filing door states where the storage came from.
///
/// The ledger grants a release only on a backing whose [`Origin`] somebody
/// stated, and the two ways this pass can answer that are different questions:
///
/// * [`Derived`](Self::Derived) — read it off the binding's initialiser
///   ([`Walker::acquisition_of`]): a fresh allocation, a call proven to hand
///   storage over, a field whose container owns it.
/// * [`Acquired`](Self::Acquired) — this body **moved** the storage out of a
///   place it already owns, so the bind has no initialiser to read. A `match`
///   payload binder taking the scrutinee's union field is the case.
///
/// Written only in this module, by the two entry points into the one filing.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum ReleaseOrigin {
    Derived,
    Acquired,
}

/// The release a backing owes, decided where its allocation is declared.
///
/// Filing the plan at the declaration is what keeps the free synchronised with
/// the alloc: the tier, the header offset and the field layout are properties
/// of *how the storage was obtained*, and a consumer that re-derived them from
/// the binding's type at emit time could disagree with what was allocated.
#[derive(Clone, Debug, PartialEq)]
pub(in super::super) enum ReleasePlan {
    /// The container that owns this storage releases it — a field or element
    /// projection parked in a local. Nothing in this scope emits a release,
    /// and the filing is what makes a second name reaching the same storage
    /// get [`Claim::Held`] instead of registering its own free.
    Container,
    /// A headerless heap array buffer (`T[N](v)` / `new T[n]`) —
    /// `DropArray`, freed at the tier and offset the allocation determined.
    Buffer(ArrayBufferDrop),
    /// A heap closure environment — `DropClosureEnv`, releasing each co-owned
    /// `Shared<T>` field named in the layout before the buffer.
    ClosureEnv(ClosureEnvDrop),
    /// A stack-promoted class value with a destructor — `StackDtor`. No
    /// allocation to free; the frame reclaims the storage.
    StackDtor(TypeId),
    /// The shape `emit_dec` reads off the binding's type: a dynamic `T[]`
    /// (`FreeArray`), a `Weak<T>` (`WeakDec`), a handle class
    /// (`CloseStdlibHandle`), an owning enum (`DropEnumPayload`), an owned
    /// object (`DropOwnedObject`).
    ByType,
    /// The value a field store displaces, released right before that store
    /// (`field_store`). Emitted where it is decided, so no scope exit reads it.
    BeforeFieldStore,
}

impl Walker<'_> {
    /// The one door a single-owner cleanup registration goes through: join the
    /// backing this initialiser reaches, state how this body obtained it when
    /// it is not already someone else's name, file the release it owes, and —
    /// only when the filing was granted — register it on the innermost cleanup
    /// scope.
    ///
    /// The provenance is the first link. A binding that reaches storage nothing
    /// here already names gets its origin from [`Walker::acquisition_of`] —
    /// an allocation, a proven call, a transferred parameter — and a binding
    /// whose initialiser is none of those originates nothing, so its claim
    /// comes back [`Claim::Unproven`] and no release is emitted. That is what
    /// keeps a call result the body did not obtain (`f.pixels()`, a getter
    /// handing back its receiver's buffer) from being freed by its caller:
    /// not a skip a producer remembers, but a fact the ledger requires.
    ///
    /// The one entry that cannot derive it is [`Self::file_release_acquired`]:
    /// a `match` payload binder's **move** is the acquisition, and that entry
    /// states `Acquired` here rather than in the caller.
    ///
    /// The four ways a binding can fail to own what it names are all expressed
    /// as ledger operations rather than as skips this function must remember:
    ///
    /// * `let b = a` — [`ReleaseLedger::alias`] merges the two names, so the
    ///   claim lands on a backing that already has a releaser and comes back
    ///   [`Claim::Held`]. `let b = xs` on a **borrowed parameter** is the same
    ///   operation against a backing the caller holds: withheld before the
    ///   walk, so the claim comes back [`Claim::Withheld`];
    /// * `let b = obj.f` — the container is the releaser, named as
    ///   [`Backed::Field`] and filed as [`ReleasePlan::Container`]; the local
    ///   joins that backing;
    /// * a binding moved out, explicitly freed, or consumed by an `own ↔
    ///   Shared` transition — withheld before the walk, so the claim comes back
    ///   [`Claim::Withheld`] whichever order the two facts were discovered in.
    ///
    /// * a call result nothing proves this body obtained — no origin is stated,
    ///   so the claim comes back [`Claim::Unproven`].
    ///
    /// [`ReleaseLedger::alias`]: axle_sema_kernel::ownership::ReleaseLedger::alias
    pub(in super::super) fn file_release(
        &mut self,
        local: LocalId,
        init: Option<&HirExpr>,
        plan: ReleasePlan,
    ) {
        let scope = self.current_scope();
        self.file_release_with(local, init, plan, scope, ReleaseOrigin::Derived);
    }

    /// [`Self::file_release`] for a binding **this body acquired by moving the
    /// storage out of another place it owns** — a `match` payload binder taking
    /// the scrutinee's union field. The binder has no initialiser to derive a
    /// provenance from, so the move itself is the acquisition.
    ///
    /// The origin is still stated in this module and nowhere else; this is the
    /// second way in through the same door, not a second door.
    pub(in super::super) fn file_release_acquired(&mut self, local: LocalId, plan: ReleasePlan) {
        let scope = self.current_scope();
        self.file_release_with(local, None, plan, scope, ReleaseOrigin::Acquired);
    }

    /// [`Self::file_release`] registered in the block `scope` names, for a
    /// filing decided where the innermost block is not the one that owes the
    /// cleanup — the store that gives a conditionally assigned local its value.
    pub(in super::super) fn file_release_in(
        &mut self,
        local: LocalId,
        init: Option<&HirExpr>,
        plan: ReleasePlan,
        scope: ScopeSerial,
    ) {
        self.file_release_with(local, init, plan, scope, ReleaseOrigin::Derived);
    }

    /// The one filing: join the backing, state the origin it lacks, claim, and
    /// register the cleanup the claim earns.
    ///
    /// The verdict stops here: this is the reader the ledger's answer is for,
    /// and a caller handed it back could only decide a second time.
    fn file_release_with(
        &mut self,
        local: LocalId,
        init: Option<&HirExpr>,
        plan: ReleasePlan,
        scope: ScopeSerial,
        origin: ReleaseOrigin,
    ) {
        self.join_backing(local, init);
        // Asked of the **backing**, not of whether the join happened: a name
        // joining a backing somebody already originated inherits that origin,
        // but a join can land on a backing nobody stated one for, and then the
        // inheritance is of nothing.
        //
        // A value-position block in an initialiser is that case: `let a =
        // [new Item(1), …]` lowers to a block binding the buffer to a temp
        // nothing files, so `a` aliases a backing with no origin and the claim
        // comes back `Unproven`.
        if self.releases.origin(&Backed::Local(local)).is_none() {
            let stated = match origin {
                ReleaseOrigin::Derived => self.acquisition_of(local, init).map(|a| a.origin()),
                ReleaseOrigin::Acquired => Some(Origin::Acquired),
            };
            if let Some(stated) = stated {
                self.releases.originate(Backed::Local(local), stated);
            }
        }
        let claim: Claim = self.releases.claim(Backed::Local(local), plan);
        if claim.is_granted() {
            self.register_cleanup_in(local, scope);
        }
    }

    /// Collapse `local` onto whatever storage its initialiser already reaches,
    /// answering whether it did — a name that joined an existing backing
    /// inherits that backing's origin and needs none of its own.
    ///
    /// Split out because the *element* projection (`arr[i]`) has no name for
    /// the container's slot: the local is filed as [`ReleasePlan::Container`]
    /// under its own name, which claims the backing without owing a release, so
    /// a downstream `let c = b` re-bind collapses onto it rather than
    /// registering a free of storage the container owns.
    pub(in super::super) fn join_backing(
        &mut self,
        local: LocalId,
        init: Option<&HirExpr>,
    ) -> bool {
        if let Some(src) = init.and_then(|e| peel_to_backed(e, self.self_param)) {
            let displaced = self.releases.alias(Backed::Local(local), src);
            self.honour(displaced);
            if let Backed::Local(source) = src {
                self.note_alias_of_field_reader(local, source);
            }
            return true;
        }
        if let Some((root, index)) = init.and_then(projection_field_key) {
            let field = Backed::Field(root, index);
            self.releases.originate(field, Origin::Held);
            let _ = self.releases.claim(field, ReleasePlan::Container);
            let displaced = self.releases.alias(Backed::Local(local), field);
            self.honour(displaced);
            self.note_field_reader(local, (root, index), init);
            return true;
        }
        if init.is_some_and(init_reads_projection) {
            self.releases.originate(Backed::Local(local), Origin::Held);
            let _ = self
                .releases
                .claim(Backed::Local(local), ReleasePlan::Container);
            return true;
        }
        false
    }

    /// File the release of the value a store into `field` displaces, answering
    /// whether it was granted.
    ///
    /// The container placed that value — every store into a field the plan
    /// admits moves a unique owner in — so its origin is held. The claim is
    /// refused only when this registry already speaks for the backing, and the
    /// release is then left out rather than emitted twice.
    pub(in super::super) fn file_displaced_field_value(&mut self, field: Backed) -> bool {
        self.releases.originate(field, Origin::Held);
        self.releases
            .claim(field, ReleasePlan::BeforeFieldStore)
            .is_granted()
    }

    /// Take the emission consequence of a ledger operation that revoked a
    /// filing.
    ///
    /// Merging two names can leave the one that held the release no longer
    /// holding it — the other side was withheld, or already had a filing of its
    /// own. The ledger reports that as [`Displaced::superseded`] precisely
    /// because the emission order is a *second* structure: a name left on the
    /// scope stack is emitted whatever the ledger decided. Dropping the report
    /// is how `let b = a; drop b;` came to free one buffer twice.
    pub(in super::super) fn honour(&mut self, displaced: Displaced<Backed>) {
        if let Some(Backed::Local(dropped)) = displaced.superseded {
            self.drop_scope_entry(dropped);
        }
    }

    /// `true` when this storage is released outside this scope's cleanup — a
    /// move into a callee, a user's own `free`, an `own ↔ Shared` transition.
    pub(in super::super) fn released_elsewhere(&self, local: LocalId) -> bool {
        self.releases.is_withheld(&Backed::Local(local))
    }

    /// `true` when an `own ↔ Shared<T>` transition reclaimed this storage in
    /// its own lowering.
    ///
    /// The one withholding a strong-refcount binding honours. Its aliases are
    /// exactly-*balanced*, so a move is a borrow and its dec still stands; a
    /// transition is a genuine consumption and the dec would double-free.
    pub(in super::super) fn consumed_by_transition(&self, local: LocalId) -> bool {
        matches!(
            self.releases.withheld_reason(&Backed::Local(local)),
            Some(Withheld::TransitionConsumed)
        )
    }

    /// The release filed against `local`'s backing, whoever filed it.
    pub(super) fn release_plan(&self, local: LocalId) -> Option<&ReleasePlan> {
        self.releases.plan(&Backed::Local(local))
    }

    /// The tier-aware buffer plan of a `DropArray` binding, `None` for every
    /// other shape.
    pub(in super::super) fn buffer_plan(&self, local: LocalId) -> Option<ArrayBufferDrop> {
        match self.release_plan(local) {
            Some(ReleasePlan::Buffer(plan)) => Some(*plan),
            Some(
                ReleasePlan::Container
                | ReleasePlan::ClosureEnv(_)
                | ReleasePlan::StackDtor(_)
                | ReleasePlan::ByType
                | ReleasePlan::BeforeFieldStore,
            )
            | None => None,
        }
    }

    /// The env-teardown layout of a `DropClosureEnv` binding — the field types
    /// codegen GEPs and the co-owned `Shared<T>` fields it decrements before
    /// freeing the buffer. Cloned, so the emit site can keep mutating the
    /// walker while it builds the statement.
    pub(in super::super) fn closure_env_layout(&self, local: LocalId) -> Option<ClosureEnvDrop> {
        match self.release_plan(local) {
            Some(ReleasePlan::ClosureEnv(layout)) => Some(layout.clone()),
            Some(
                ReleasePlan::Container
                | ReleasePlan::Buffer(_)
                | ReleasePlan::StackDtor(_)
                | ReleasePlan::ByType
                | ReleasePlan::BeforeFieldStore,
            )
            | None => None,
        }
    }

    /// The class whose destructor a `StackDtor` binding runs, `None` for every
    /// other shape.
    pub(in super::super) fn stack_dtor_class(&self, local: LocalId) -> Option<TypeId> {
        match self.release_plan(local) {
            Some(ReleasePlan::StackDtor(class)) => Some(*class),
            Some(
                ReleasePlan::Container
                | ReleasePlan::Buffer(_)
                | ReleasePlan::ClosureEnv(_)
                | ReleasePlan::ByType
                | ReleasePlan::BeforeFieldStore,
            )
            | None => None,
        }
    }

    /// `local` is a second name for a local that already reads a field: it
    /// reaches the field's storage too, so a release through it must find the
    /// same container place (`let a = h.buf; let b = a; drop b;`). Deciding the
    /// place from the direct reader alone is the spelling drift this ledger
    /// exists to remove.
    fn note_alias_of_field_reader(&mut self, local: LocalId, source: LocalId) {
        let scope = self.current_scope();
        if let Some(group) = self
            .field_aliases
            .values_mut()
            .find(|group| group.locals.iter().any(|reader| reader.local == source))
        {
            group.locals.push(FieldReader { local, scope });
        }
    }

    /// Record that `local` reads `key`, and how that place is written.
    ///
    /// Two later questions read it, both about the same storage: a store to the
    /// field abandons what it held, and one of these locals may release it
    /// (`field_store`); and a `free` reaching the storage through any
    /// of them must clear the place, because the container's teardown releases
    /// it too (`clear_freed_place`).
    fn note_field_reader(&mut self, local: LocalId, key: (PlaceRoot, u32), init: Option<&HirExpr>) {
        let Some(HirExprKind::Field(field)) = init.map(|e| &e.kind) else {
            return;
        };
        let field_ty = init.map(|e| e.ty.clone()).unwrap_or(HirType::Unit);
        let origin = field.origin;
        let receiver_ty = field.receiver.ty.clone();
        // The innermost open block is the declaration's own — this runs from
        // `join_backing`, at the `let`.
        let scope = self.current_scope();
        let entry = self.field_aliases.entry(key).or_default();
        entry.locals.push(FieldReader { local, scope });
        entry.slot.get_or_insert(ContainerSlot {
            root: key.0,
            index: key.1,
            origin,
            receiver_ty,
            field_ty,
        });
    }

    /// The container place `local` reads, when it reads one — the rendering
    /// half of what the ledger holds as an identity.
    pub(in super::super) fn container_slot_of(&self, local: LocalId) -> Option<ContainerSlot> {
        self.field_aliases
            .values()
            .find(|group| group.locals.iter().any(|r| r.local == local))
            .and_then(|group| group.slot.clone())
    }
}

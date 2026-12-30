//! Files the names of one body against the kernel's release ledger. It records which names reach
//! heap storage, the release each backing owes, and the one door a cleanup registration goes
//! through.
//!
//! Entry: nothing is filed until a declaration reaches [`Walker::file_release`]. Exit: every
//! backing carries at most one release, and the scope stack holds exactly the bindings whose
//! claim is still granted. So the cleanup emitted at scope exit is the only release that
//! backing gets.
//!
//! The scope stack is kept in step with the ledger. The ledger reports a revoked filing
//! rather than reaching into the stack, so every operation that can revoke one ends in
//! [`Walker::honour`]. [`Displaced`] is `#[must_use]`, so forgetting to honour it is a
//! compile error. Without that check, `let b = a; drop b;` would free one buffer twice.
//!
//! `ReleaseLedger` holds the collapse rule: a release is filed against the backing. Aliases
//! collapse onto it, and a second filing is refused rather than created.
//!
//! The names filed against, and the reasons withheld, live in [`vocab`].
//!
//! A `HeapShared<T>` binding is never filed. Its discipline is balanced, not once-only: every
//! alias keeps its own `RefcountDec`. Granting one release per backing would drop a dec an
//! alias owes. Such a binding registers directly, and the ledger never sees it.

mod inherited;
mod lookup;
mod plan;
mod vocab;

#[cfg(test)]
mod counted_argument_tests;

pub(in super::super) use plan::{CarriedField, ReleasePlan};
pub(in super::super) use vocab::{Backed, FieldReader, LoanCause, Withheld};

use axle_hir_core::ids::{LocalId, TypeId};
use axle_hir_core::ty::HirType;

use axle_hir::expr::{HirExpr, HirExprKind};

use axle_sema_ownership::ledger::{Claim, Displaced, Origin};

use super::scope::{DecidedBy, ExitPaths, ScopeSerial};
use crate::hir_passes::memory::drop_insertion::program::collectors::{
    init_reads_projection, peel_to_backed, RootedField,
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
    /// The field, and the `self` or bare local it hangs off.
    pub(in super::super) field: RootedField,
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
/// * [`Self::Derived`] — read it off the binding's initialiser
///   ([`Walker::origin_of`]): a fresh allocation, a call proven to hand
///   storage over, a field whose container owns it.
/// * [`Self::Acquired`] — this body **moved** the storage out of a
///   place it already owns, so the bind has no initialiser to read. A `match`
///   payload binder taking the scrutinee's union field is the case.
///
/// Written only in this module, by the two entry points into the one filing.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum ReleaseOrigin {
    Derived,
    Acquired,
}

/// Where a filing registers its cleanup, how its origin is stated, which exits run it
/// and in what order — what the one filing needs besides the binding.
struct Filing {
    scope: ScopeSerial,
    origin: ReleaseOrigin,
    paths: ExitPaths,
    decided: DecidedBy,
}

impl Walker<'_> {
    /// The one door for a single-owner cleanup. It joins the backing the initialiser reaches,
    /// states how this body obtained storage the local does not already own, files the
    /// release, and registers the cleanup only when the claim was granted.
    ///
    /// A binding whose initialiser is no allocation, proven call or transferred parameter
    /// originates nothing. Its claim comes back [`Claim::Unproven`], so no release is
    /// emitted. This keeps a call result the body did not obtain (a getter returning its
    /// receiver's buffer) from being freed by its caller.
    ///
    /// The ways a binding can fail to own what it names are ledger operations, not skips:
    ///
    /// * `let b = a` aliases `b` onto `a`'s backing, which already has a releaser, so the claim is
    ///   [`Claim::Held`]. `let b = xs` on a borrowed parameter is withheld before the walk, so the
    ///   claim is [`Claim::Withheld`].
    /// * `let b = obj.f` makes the container the releaser ([`Backed::Field`],
    ///   [`ReleasePlan::Container`]).
    /// * A binding moved out, explicitly freed, or consumed by an `own` to `Shared` transition is
    ///   withheld before the walk, whatever order the facts are found in.
    ///
    pub(in super::super) fn file_release(
        &mut self,
        local: LocalId,
        init: Option<&HirExpr>,
        plan: ReleasePlan,
    ) {
        self.file_release_on(local, init, plan, ExitPaths::EveryExit);
    }

    /// [`Self::file_release`] for a release that runs only at the exits `paths`
    /// names — the filing of an object whose tasks are awaited before a normal
    /// exit and may still run at an unwinding one.
    pub(in super::super) fn file_release_on(
        &mut self,
        local: LocalId,
        init: Option<&HirExpr>,
        plan: ReleasePlan,
        paths: ExitPaths,
    ) {
        let scope = self.current_scope();
        let filing = Filing {
            scope,
            origin: ReleaseOrigin::Derived,
            paths,
            decided: DecidedBy::Declaration,
        };
        self.file_release_with(local, init, plan, filing);
    }

    /// [`Self::file_release`] for a binding this body acquired by moving storage out of
    /// another place it owns, such as a `match` payload binder taking the scrutinee's union
    /// field. The move itself is the acquisition, since there is no initialiser to derive it
    /// from.
    ///
    /// A struct literal that takes some fields and carries others is the same case, and so is
    /// a binding that starts at null (`bindings::null_start`). This is the second way into
    /// the one door.
    pub(in super::super) fn file_release_acquired(&mut self, local: LocalId, plan: ReleasePlan) {
        let filing = Filing {
            scope: self.current_scope(),
            origin: ReleaseOrigin::Acquired,
            paths: ExitPaths::EveryExit,
            decided: DecidedBy::Declaration,
        };
        self.file_release_with(local, None, plan, filing);
    }

    /// [`Self::file_release_acquired`] for a value the walker itself took out of
    /// a binding — the snapshot of what a reassignment displaces — registered in
    /// the declaring block `scope` and run only at the exits `paths` names.
    ///
    /// Reached through the re-arm door, `Walker::rearm`, alone: it holds the
    /// guard on `scope`.
    pub(super) fn file_release_acquired_in(
        &mut self,
        local: LocalId,
        plan: ReleasePlan,
        scope: ScopeSerial,
        paths: ExitPaths,
    ) {
        let filing = Filing {
            scope,
            origin: ReleaseOrigin::Acquired,
            paths,
            decided: DecidedBy::Store,
        };
        self.file_release_with(local, None, plan, filing);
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
        let filing = Filing {
            scope,
            origin: ReleaseOrigin::Derived,
            paths: ExitPaths::EveryExit,
            decided: DecidedBy::Store,
        };
        self.file_release_with(local, init, plan, filing);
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
        filing: Filing,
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
            let stated = match filing.origin {
                ReleaseOrigin::Derived => self.origin_of(local, init),
                ReleaseOrigin::Acquired => Some(Origin::Acquired),
            };
            if let Some(stated) = stated {
                self.releases.originate(Backed::Local(local), stated);
            }
        }
        let claim: Claim = self.releases.claim(Backed::Local(local), plan);
        if claim.is_granted() {
            self.register_release_in(local, filing.scope, filing.paths, filing.decided);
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
        if let Some(src) = init.and_then(|e| self.backing_named_by(e)) {
            let displaced = self.releases.alias(Backed::Local(local), src);
            self.honour(displaced);
            if let Backed::Local(source) = src {
                self.note_alias_of_field_reader(local, source);
            }
            return true;
        }
        if let Some(read) = init.and_then(RootedField::read_by) {
            let field = Backed::Field(read);
            self.releases.originate(field, Origin::Held);
            let _ = self.releases.claim(field, ReleasePlan::Container);
            let displaced = self.releases.alias(Backed::Local(local), field);
            self.honour(displaced);
            self.note_field_reader(local, read, init);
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

    /// The backing a binding initialised by `init` names a second time: the
    /// place `init` reads, or the one argument a call's result may be
    /// (`return self` hands the receiver back), so moving the binding moves
    /// that argument and the ledger cannot read it as a fresh owner.
    ///
    /// A counted argument is never that result: its handle is released through
    /// its count, and a result joined to it would file the release of its own
    /// type against the handle.
    fn backing_named_by(&self, init: &HirExpr) -> Option<Backed> {
        if let Some(src) = peel_to_backed(init, self.self_param) {
            return Some(src);
        }
        match self.callee_returns().arguments_named_by(init).as_slice() {
            [argument] => {
                peel_to_backed(argument, self.self_param).filter(|name| !self.is_counted(name))
            }
            _ => None,
        }
    }

    /// `true` when `name` is a local holding a count rather than the object.
    fn is_counted(&self, name: &Backed) -> bool {
        match name {
            Backed::Local(local) => self.release_is_a_count(*local),
            Backed::Param(_) | Backed::Field(..) => false,
        }
    }

    /// File the release of the value a store into `field` displaces, answering
    /// with the ledger's verdict.
    ///
    /// The container placed that value — every store into a field the plan
    /// admits moves a unique owner in — so its origin is held. The claim is
    /// refused when this registry already speaks for the backing, and the
    /// release is then left out rather than emitted twice; the caller reads
    /// which refusal it was.
    pub(in super::super) fn file_displaced_field_value(&mut self, field: Backed) -> Claim {
        self.releases.originate(field, Origin::Held);
        self.releases.claim(field, ReleasePlan::BeforeFieldStore)
    }

    /// Takes the emission consequence of a ledger operation that revoked a filing.
    ///
    /// Merging two names can leave the holder of the release without it. The ledger reports
    /// this as [`Displaced::superseded`]. The scope stack is a second structure, and it emits
    /// a name it still holds whatever the ledger decided, so the report must be honoured.
    pub(in super::super) fn honour(&mut self, displaced: Displaced<Backed>) {
        if let Some(Backed::Local(dropped)) = displaced.superseded {
            self.drop_scope_entry(dropped);
        }
    }

    /// `local` is a second name for a local that already reads a field. It reaches the
    /// field's storage too, so a release through it must find the same container place (`let
    /// a = h.buf; let b = a;`).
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

    /// Records that `local` reads `read`, and how that place is written.
    ///
    /// A store to the field abandons what it held, and one of these locals may release it
    /// (`field_store`). A `free` through any of them must clear the place, since the container's
    /// teardown releases it too (`clear_freed_place`).
    fn note_field_reader(&mut self, local: LocalId, read: RootedField, init: Option<&HirExpr>) {
        let Some(HirExprKind::Field(field)) = init.map(|e| &e.kind) else {
            return;
        };
        let field_ty = init.map(|e| e.ty.clone()).unwrap_or(HirType::Unit);
        let origin = field.origin;
        let receiver_ty = field.receiver.ty.clone();
        // The innermost open block is the declaration's own — this runs from
        // `join_backing`, at the `let`.
        let scope = self.current_scope();
        let entry = self.field_aliases.entry(read).or_default();
        entry.locals.push(FieldReader { local, scope });
        entry.slot.get_or_insert(ContainerSlot {
            field: read,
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

#[cfg(test)]
mod tests {
    use axle_hir_core::ids::{LocalId, TypeId};

    use axle_hir::program::{HirFunction, HirProgram};
    use axle_hir::stmt::{HirStmt, HirStmtKind};
    use axle_hir::visitor::{walk_hir_stmt, HirVisit};

    use super::*;
    use crate::hir_passes::memory::drop_insertion::program::closure_env::ClosureEnvDrop;
    use crate::hir_passes::memory::drop_insertion::test_support::{
        local_named, local_operand, Fixture,
    };

    /// The class a stack-promoted value in these tests is an instance of.
    const STACK_CLASS: TypeId = TypeId::new(3);

    /// The local a release statement frees, `None` for any other statement.
    fn released_by(stmt: &HirStmt) -> Option<LocalId> {
        match &stmt.kind {
            HirStmtKind::FreeArray { ptr, .. } | HirStmtKind::DropArray { ptr, .. } => {
                match &ptr.kind {
                    HirExprKind::Local(local) => Some(*local),
                    _ => None,
                }
            }
            _ => None,
        }
    }

    /// Every local a release statement anywhere in a body frees, in emission
    /// order. A tally of releases cannot tell two buffers freed once each from one
    /// buffer freed twice, so the tests below count per local.
    #[derive(Default)]
    struct ReleasedLocals {
        locals: Vec<LocalId>,
    }

    impl HirVisit for ReleasedLocals {
        fn visit_stmt(&mut self, stmt: &HirStmt) {
            self.locals.extend(released_by(stmt));
            walk_hir_stmt(self, stmt);
        }
    }

    fn released_locals(f: &HirFunction) -> Vec<LocalId> {
        let mut released = ReleasedLocals::default();
        released.visit_block(&f.body);
        released.locals
    }

    /// How many release statements in `f` free one of `names`.
    fn releases_of(f: &HirFunction, names: &[LocalId]) -> usize {
        released_locals(f)
            .iter()
            .filter(|local| names.contains(*local))
            .count()
    }

    /// Whether a statement directly in the body's own list frees `local`. A
    /// release inside a loop body is not in that list.
    fn released_at_top_level(f: &HirFunction, local: LocalId) -> bool {
        f.body
            .stmts
            .iter()
            .any(|stmt| released_by(stmt) == Some(local))
    }

    fn function_named<'a>(program: &'a HirProgram, name: &str) -> &'a HirFunction {
        program
            .functions
            .iter()
            .find(|f| f.name == name)
            .expect("the fixture declares the function")
    }

    /// A binding filed through the acquired door holds the plan it was filed
    /// with, which is what codegen and the buffer readers see.
    #[test]
    fn test_release_plan_of_an_acquired_binding_is_the_plan_filed() {
        let mut fx = Fixture::new();
        let mut w = fx.walker();
        w.file_release_acquired(LocalId::new(0), ReleasePlan::ByType);
        assert_eq!(w.release_plan(LocalId::new(0)), Some(&ReleasePlan::ByType));
    }

    /// A second name joining a backing that already has its release does not
    /// take a plan of its own: the first filing is the one the backing owes.
    #[test]
    fn test_release_second_filing_on_an_aliased_name_keeps_the_first_plan() {
        let mut fx = Fixture::new();
        let mut w = fx.walker();
        w.file_release_acquired(LocalId::new(0), ReleasePlan::ByType);
        assert!(w.join_backing(LocalId::new(1), Some(&local_operand(LocalId::new(0)))));
        w.file_release_acquired(LocalId::new(1), ReleasePlan::Container);
        assert_eq!(w.release_plan(LocalId::new(1)), Some(&ReleasePlan::ByType));
    }

    /// A stack-dtor plan answers only for the binding it was filed against.
    #[test]
    fn test_stack_dtor_class_answers_only_for_a_stack_dtor_plan() {
        let mut fx = Fixture::new();
        let mut w = fx.walker();
        w.file_release_acquired(LocalId::new(0), ReleasePlan::StackDtor(STACK_CLASS));
        assert!(w.stack_dtor_class(LocalId::new(0)) == Some(STACK_CLASS));
        assert!(w.stack_dtor_class(LocalId::new(1)).is_none());
    }

    /// A closure-env plan carries its layout to the emit site; a binding with no
    /// plan has none.
    #[test]
    fn test_closure_env_layout_answers_only_for_a_closure_env_plan() {
        let mut fx = Fixture::new();
        let mut w = fx.walker();
        w.file_release_acquired(
            LocalId::new(0),
            ReleasePlan::ClosureEnv(ClosureEnvDrop::default()),
        );
        assert!(w.closure_env_layout(LocalId::new(0)).is_some());
        assert!(w.closure_env_layout(LocalId::new(1)).is_none());
    }

    /// A field store's displaced value is released once per backing: the second
    /// claim on the same storage is refused, so the store cannot free it twice.
    #[test]
    fn test_displaced_field_value_is_released_once_per_backing() {
        let mut fx = Fixture::new();
        let mut w = fx.walker();
        let field = Backed::Local(LocalId::new(0));
        assert!(w.file_displaced_field_value(field).is_granted());
        assert!(matches!(
            w.file_displaced_field_value(field),
            Claim::Held(_)
        ));
    }

    /// `let b = a; let c = b;` names one buffer three ways, and exactly one of the
    /// names owes its release: each later name collapses onto the backing and its
    /// claim comes back held.
    #[test]
    fn test_release_an_alias_chain_of_one_buffer_releases_it_once() {
        let source = r#"
fn chain() : i32 {
    let a : i8[] = new i8[4];
    let b : i8[] = a;
    let c : i8[] = b;
    return c[0] as i32;
}
"#;
        let program = crate::tests::analyze_code_uninlined(source);
        let chain = function_named(&program, "chain");
        let names = [
            local_named(chain, "a"),
            local_named(chain, "b"),
            local_named(chain, "c"),
        ];
        assert_eq!(
            releases_of(chain, &names),
            1,
            "one buffer, three names, one release"
        );
    }

    /// A borrowed parameter's buffer belongs to the caller, so a local that
    /// aliases it releases nothing either.
    #[test]
    fn test_release_an_alias_of_a_borrowed_parameter_releases_nothing() {
        let source = r#"
fn view(xs : i8[]) : i32 {
    let b : i8[] = xs;
    return b[0] as i32;
}
"#;
        let program = crate::tests::analyze_code_uninlined(source);
        let view = function_named(&program, "view");
        let b = local_named(view, "b");
        assert_eq!(
            releases_of(view, &[b]),
            0,
            "the caller keeps the buffer it passed in"
        );
    }

    /// An explicit `drop` through an alias frees the buffer, and the scope exit
    /// then has nothing left to release for either name.
    #[test]
    fn test_release_an_explicit_drop_of_an_alias_frees_once() {
        let source = r#"
fn dropped() : i32 {
    let a : i8[] = new i8[4];
    var b : i8[] = a;
    drop b;
    return 0;
}
"#;
        let program = crate::tests::analyze_code_uninlined(source);
        let dropped = function_named(&program, "dropped");
        let names = [local_named(dropped, "a"), local_named(dropped, "b")];
        assert_eq!(
            releases_of(dropped, &names),
            1,
            "the explicit drop is the one release of the buffer"
        );
    }

    /// A buffer returned by a call is owned by the caller, and an alias of it
    /// collapses onto that ownership: one release for the two names, none in the
    /// callee that built and returned it.
    #[test]
    fn test_release_an_alias_of_a_call_result_releases_it_once() {
        let source = r#"
fn make() : i64[] {
    var buf : i64[] = new i64[4];
    buf[0] = 9;
    return buf;
}

fn main() : i32 {
    let b : i64[] = make();
    let a : i64[] = b;
    return a[0] as i32;
}
"#;
        let program = crate::tests::analyze_code_uninlined(source);
        let main = function_named(&program, "main");
        let make = function_named(&program, "make");
        let names = [local_named(main, "a"), local_named(main, "b")];
        assert_eq!(releases_of(main, &names), 1);
        assert_eq!(
            releases_of(make, &[local_named(make, "buf")]),
            0,
            "the returned buffer is handed to the caller, not freed by the callee"
        );
    }

    /// A heap buffer declared in a loop body is released by that body, once per
    /// iteration, and not by the enclosing function's own list. The alias keeps
    /// it on the heap: a buffer only indexed would be bumped in the arena and
    /// reclaimed by the iteration's rewind.
    #[test]
    fn test_release_a_buffer_declared_in_a_loop_is_released_in_the_loop_body() {
        let source = r#"
fn loopy(n : i32) : i32 {
    var total : i32 = 0;
    for (i of 0..n) {
        var a : i8[] = new i8[n + 4];
        a[0] = i as i8;
        let pinned : i8[] = a;
        total = total + (a[0] as i32);
    }
    return total;
}
"#;
        let program = crate::tests::analyze_code_uninlined(source);
        let loopy = function_named(&program, "loopy");
        let a = local_named(loopy, "a");
        assert_eq!(releases_of(loopy, &[a]), 1);
        assert!(
            !released_at_top_level(loopy, a),
            "the release belongs to the loop body, not to the function's list"
        );
    }

    /// Each exit that leaves the function with the buffer still in scope releases
    /// it on its own path: the early `return` and the closing one. The alias
    /// names the buffer as a whole value, which keeps it on the heap with a
    /// release; a buffer only indexed would live in the frame's arena.
    #[test]
    fn test_release_an_early_return_releases_the_buffer_on_its_own_path() {
        let source = r#"
fn early(n : i32) : i32 {
    var a : i8[] = new i8[n + 4];
    a[0] = 1 as i8;
    let pinned : i8[] = a;
    if (n > 0) {
        return 1;
    }
    return 0;
}
"#;
        let program = crate::tests::analyze_code_uninlined(source);
        let early = function_named(&program, "early");
        let a = local_named(early, "a");
        assert_eq!(
            releases_of(early, &[a]),
            2,
            "one release on the early return, one on the closing return"
        );
    }

    /// A `break` leaves the loop body, so the buffer is released at the `break`
    /// and nothing is appended after it, where it would be unreachable and free
    /// the buffer a second time.
    #[test]
    fn test_release_a_buffer_before_a_break_is_not_released_again_after_it() {
        let source = r#"
fn brk(n : i32) : i32 {
    let i : i32 = 0;
    while (i < n) {
        var a : i8[] = new i8[n + 4];
        a[0] = 1 as i8;
        let pinned : i8[] = a;
        break;
    }
    return 0;
}
"#;
        let program = crate::tests::analyze_code_uninlined(source);
        let brk = function_named(&program, "brk");
        let a = local_named(brk, "a");
        assert_eq!(releases_of(brk, &[a]), 1);
    }
}

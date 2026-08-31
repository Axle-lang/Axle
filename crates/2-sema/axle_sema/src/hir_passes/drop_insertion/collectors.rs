//! Pre-walk collectors for drop-insertion.
//!
//! Scope-exit cleanup must know, *before* the rewrite walk, three facts
//! about each local so it can decide which scope-exit release to emit
//! (and which to skip to avoid a double-free):
//!
//! - [`collect_locals`] — every local an exit value reads (so a
//!   returned binding is not freed under it).
//! - [`collect_transition_consumed`] — locals consumed by an `own ↔
//!   Shared<T>` transition (the transition lowering frees them itself).
//! - [`collect_moved_out`] — locals moved out of the scope (passed as a
//!   call argument, stored into a field, or spawned) whose new owner
//!   frees them.
//!
//! Each is a small `HirVisit` pass over the function body.

use super::release::Backed;
use axle_hir::visitor::{walk_hir_expr, walk_hir_stmt, HirVisit};
use axle_hir::{
    HirBlock, HirCallTarget, HirExpr, HirExprKind, HirLValue, HirProgram, HirStmt, HirStmtKind,
    HirType, HirTypeDef, LocalId, MethodId, ParamId, TypeId,
};
use axle_hir_facts::ownership::retention::OwnershipFacts;
use axle_hir_facts::place::alias;
use std::collections::HashSet;

/// Enum `TypeId`s with ≥1 resource-owning payload field (`string` or an
/// owning object `HeapOwned<User>`) — a local of one gets a scope-exit
/// `DropEnumPayload`. A scalar-only / payload-free enum has nothing to drop,
/// so it is excluded. Keyed off [`HirType::enum_payload_owns_resource`], the
/// same predicate the declaration gate and the codegen drop lowering read.
pub(super) fn collect_owning_enums(program: &HirProgram) -> HashSet<TypeId> {
    program
        .types
        .iter()
        .filter_map(|(id, def)| match def {
            HirTypeDef::Enum { variants, .. }
                if variants
                    .iter()
                    .any(|v| v.fields.iter().any(|t| t.enum_payload_owns_resource())) =>
            {
                Some(*id)
            }
            _ => None,
        })
        .collect()
}

/// Collect every `LocalId` referenced (read) anywhere inside `expr`.
pub(super) fn collect_locals(expr: &HirExpr) -> HashSet<LocalId> {
    axle_hir::collect_local_reads(expr)
}

/// Collect the locals that may *alias the value* `expr` produces — the
/// subset of reads that genuinely escape through a `return expr` and so
/// must outlive the scope-exit cleanup.
///
/// The difference from [`collect_locals`]: a local passed as a **borrowed
/// positional argument to a free function** cannot be the call's return
/// value (E0513 forbids returning a borrow), so the fresh value can never
/// alias it — that local is pruned from the escaping set and stays
/// freeable at the return. Everything else is kept conservatively: a
/// directly-returned local, a field/index projection, an `own` argument
/// (the callee may hand it back), and every method / constructor / builtin
/// argument (a receiver returns `self`; a ctor stores args into fields).
pub(super) fn collect_exit_escaping_locals(
    expr: &HirExpr,
    facts: &OwnershipFacts,
) -> HashSet<LocalId> {
    let mut v = ExitEscapeCollector {
        locals: HashSet::new(),
        facts,
    };
    v.visit_expr(expr);
    v.locals
}

/// Collect every local that is the direct operand of an `own ↔
/// Shared<T>` transition (`ShareOwned` / `TryUnwrapShared`). The
/// transition lowering frees / drops that operand itself, so the
/// cleanup walker must skip its scope-exit release to avoid a
/// double-free.
pub(super) fn collect_transition_consumed(body: &HirBlock) -> HashSet<LocalId> {
    let mut v = TransitionConsumedCollector::default();
    v.visit_block(body);
    v.consumed
}

/// Collect every local that is *moved out* of its scope — passed to an
/// `own` parameter of a call, stored into a field / array slot / through
/// a pointer, or spawned. Its new owner is responsible for freeing it, so
/// a `Shared.try_unwrap` recovery, a heap array buffer, or a `Call`-init
/// owned object in this set must be skipped by the scope-exit drop to
/// avoid a double-free.
///
/// Move vs borrow is read off the callee's parameter ownership
/// (`callee_ownership` / `method_fids`): an argument to an **`own`** param
/// is a move; to a **borrowed** param or method receiver it is not — so a
/// `let m = make(); m.use();` binding stays freeable here. An unknown
/// callee (constructor / builtin / lambda / import — no param list) is
/// conservatively treated as a move, which at worst leaks (memory-safe).
pub(super) fn collect_moved_out(
    body: &HirBlock,
    facts: &OwnershipFacts,
    teardown: TeardownFacts<'_>,
) -> HashSet<LocalId> {
    let mut v = MovedOutCollector {
        moved: HashSet::new(),
        facts,
        teardown,
        declaring: None,
    };
    v.visit_block(body);
    v.moved
}

/// Collect every local released by an explicit `free(local)` statement.
/// `handle_stmt` does not consume `HirStmtKind::Free`, so a binding the
/// user frees by hand must be skipped by the scope-exit array drop —
/// registering it too would double-free.
pub(super) fn collect_explicit_freed(body: &HirBlock) -> HashSet<LocalId> {
    let mut v = ExplicitFreeCollector::default();
    v.visit_block(body);
    v.freed
}

/// Collect every handle-class local whose own `close` teardown method is
/// invoked explicitly in the body (`h.close()`). Such a call already hands
/// back the handle's single `i64` registry slot, so registering a scope-exit
/// `CloseStdlibHandle` for the same local double-releases it (`handles::release`
/// reconstructs a `Box` — a double-free / SIGSEGV, not a silent no-op). The
/// declaration gate already skips a `moved_out` / `explicit_freed` handle for
/// exactly this reason; this is the method-call teardown shape that gate could
/// not see (`collect_explicit_freed` only recognises `HirStmtKind::Free`).
/// `handle_teardown_methods` is the `(class, method)` identity of each handle
/// class's `close`, resolved once in `run` from `stdlib_handle_teardowns`.
pub(super) fn collect_explicit_handle_closes(
    body: &HirBlock,
    handle_teardown_methods: &HashSet<(TypeId, MethodId)>,
) -> HashSet<LocalId> {
    let mut v = ExplicitHandleCloseCollector {
        teardowns: handle_teardown_methods,
        closed: HashSet::new(),
    };
    v.visit_block(body);
    v.closed
}

struct ExplicitHandleCloseCollector<'a> {
    teardowns: &'a HashSet<(TypeId, MethodId)>,
    closed: HashSet<LocalId>,
}

impl HirVisit for ExplicitHandleCloseCollector<'_> {
    fn visit_expr(&mut self, expr: &HirExpr) {
        // A handle method call carries its receiver as the first argument
        // (`h.close()` → `Method{class, method}` with `args = [Local(h)]`).
        if let HirExprKind::Call(c) = &expr.kind {
            if let HirCallTarget::Method { class, method } = c.target {
                if self.teardowns.contains(&(class, method)) {
                    if let Some(recv) = c.args.first() {
                        if let HirExprKind::Local(id) = recv.kind {
                            self.closed.insert(id);
                        }
                    }
                }
            }
        }
        walk_hir_expr(self, expr);
    }
}

struct ExitEscapeCollector<'a> {
    locals: HashSet<LocalId>,
    facts: &'a OwnershipFacts,
}

impl HirVisit for ExitEscapeCollector<'_> {
    fn visit_expr(&mut self, expr: &HirExpr) {
        match &expr.kind {
            HirExprKind::Local(id) => {
                self.locals.insert(*id);
            }
            // A free-function call yields a fresh value (or one of its
            // `own` args): descend only into the arguments the callee may
            // hand back. A borrowed positional arg cannot be the return
            // (E0513), so pruning its subtree keeps that local freeable.
            HirExprKind::Call(c) if matches!(c.target, HirCallTarget::Function(_)) => {
                for (i, a) in c.args.iter().enumerate() {
                    if self.facts.retains_arg(&c.target, i) {
                        self.visit_expr(a);
                    }
                }
            }
            // An `ArrayConcat` (`[...a, b]` / `a + b` / `a.concat(b)`) allocates
            // a FRESH buffer and COPIES each segment into it — scalars by value,
            // `Shared<U>` by a per-slot `RefcountInc` (`copy_inc`), a borrowed
            // `string` by pointer. No operand's storage is aliased by the
            // result, so no source local escapes through it: pruning the subtree
            // keeps every spread/element source freeable (else a `return a + b`
            // or a block-valued concat would leak its source buffers — and their
            // per-slot `Shared` refs).
            HirExprKind::ArrayConcat { .. } => {}
            // `arr[i] = s` in a block's tail (or a `return`): the block's
            // value is `s`, and `s` is what escapes. The array is the
            // *destination*, not a way out — walking into the target's
            // receiver marked it escaping and suppressed its scope-exit
            // free, leaking the pointer buffer.
            //
            // Only when the escaping value is a `string`. A local array's
            // elements are classified `StringElemOwnership::Borrowed`
            // (`walker_ops::classify_array_element`), so its cleanup is
            // `ArrayElementCleanup::None`: freeing the buffer frees the
            // pointers, never the strings they point at, and the escaped
            // handle survives untouched.
            //
            // Every other element type keeps the old behaviour, and must:
            // an owning element (`HeapOwned<U>[]`, `Shared<U>[]`) carries a
            // real per-slot cleanup, so freeing the array *would* free the
            // value that just escaped. The narrow gate is the whole
            // soundness argument — widening it past `string` reopens a
            // use-after-free.
            HirExprKind::Assign(a)
                if matches!(a.target, HirLValue::Index { .. })
                    && matches!(a.value.ty, HirType::String) =>
            {
                if let HirLValue::Index { idx, .. } = &a.target {
                    self.visit_expr(idx);
                }
                self.visit_expr(&a.value);
            }
            _ => walk_hir_expr(self, expr),
        }
    }
}

#[derive(Default)]
struct TransitionConsumedCollector {
    consumed: HashSet<LocalId>,
}

impl HirVisit for TransitionConsumedCollector {
    fn visit_expr_post(&mut self, expr: &HirExpr) {
        if let HirExprKind::ShareOwned(inner) | HirExprKind::TryUnwrapShared(inner) = &expr.kind {
            if let HirExprKind::Local(id) = inner.kind {
                self.consumed.insert(id);
            }
        }
    }
}

#[derive(Default)]
struct ExplicitFreeCollector {
    freed: HashSet<LocalId>,
}

impl HirVisit for ExplicitFreeCollector {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        if let HirStmtKind::Free(e) = &stmt.kind {
            if let HirExprKind::Local(id) = e.kind {
                self.freed.insert(id);
            }
        }
        walk_hir_stmt(self, stmt);
    }
}

/// The two facts that decide whether an object's teardown will actually run,
/// read from the same tables `classify::stack_dtor_class` reads so the move
/// set and the teardown registration cannot disagree.
#[derive(Clone, Copy)]
pub(super) struct TeardownFacts<'a> {
    /// Classes that have a destructor registered. A class without one releases
    /// no field, so nothing takes over an argument parked in it.
    pub(super) destructors: &'a HashSet<TypeId>,
    /// Locals the body writes after their declaration. A teardown is
    /// registered against the *local*, and `classify` withholds it for a
    /// rebound one — so nothing releases what that object holds either.
    pub(super) rebound_locals: &'a HashSet<u32>,
}

struct MovedOutCollector<'a> {
    moved: HashSet<LocalId>,
    facts: &'a OwnershipFacts,
    teardown: TeardownFacts<'a>,
    /// The local this allocation is being bound to, when the site is a
    /// declaration's initialiser.
    declaring: Option<u32>,
}

impl MovedOutCollector<'_> {
    /// Note the arguments of a `new Class(args)` site that the constructor
    /// keeps past the call.
    ///
    /// A strong-refcounted argument is **co-owned, not moved**: storing it in
    /// a field raises a `RefcountInc` (`refcount_balance`) and the source
    /// local keeps its own scope-exit dec, balanced against the object's
    /// teardown dec. Marking it moved would suppress the source dec and leak
    /// the block — the same exclusion the `EnumCtor` payload arm makes, and
    /// for the same reason.
    /// Will something release what this object keeps?
    ///
    /// Moving an argument out hands its release to the object's teardown, so
    /// the reading is not "does the constructor keep it" alone — it is "does
    /// the constructor keep it **and** will a teardown later release what it
    /// kept". Answering yes when no teardown runs suppresses the source
    /// release and leaks; answering no when one does runs both and double
    /// frees. Neither direction is safe by default, which is why this asks the
    /// same two questions `classify` asks rather than defaulting either way.
    fn teardown_will_run(&self, class: TypeId) -> bool {
        if !self.teardown.destructors.contains(&class) {
            return false;
        }
        // A site that is not a declaration's initialiser (a temporary handed
        // straight to a call) keeps the move: its object is not a binding this
        // scope releases, so the source local must not release it either.
        self.declaring
            .is_none_or(|l| !self.teardown.rebound_locals.contains(&l))
    }

    fn note_ctor_args(&mut self, class: TypeId, args: &[HirExpr]) {
        if !self.teardown_will_run(class) {
            return;
        }
        for (i, a) in args.iter().enumerate() {
            let HirExprKind::Local(id) = a.kind else {
                continue;
            };
            if a.ty.is_strong_refcounted() {
                continue;
            }
            if self.facts.ctor_retains_arg(class.0, i) {
                self.moved.insert(id);
            }
        }
    }
}

impl HirVisit for MovedOutCollector<'_> {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        if let HirStmtKind::VariableDecl(d) = &stmt.kind {
            let outer = self.declaring.replace(d.local.0);
            walk_hir_stmt(self, stmt);
            self.declaring = outer;
            return;
        }
        walk_hir_stmt(self, stmt);
    }

    /// Rebinding a local (`h = new Holder(..)`) allocates into the same slot a
    /// declaration would, so the site must answer the teardown question about
    /// that local too. Mirrors [`Self::visit_stmt`]; the default `visit_expr`
    /// contract (walk, then fire the post hook) is reproduced by hand because
    /// overriding it takes ownership of both halves.
    fn visit_expr(&mut self, expr: &HirExpr) {
        if let HirExprKind::Assign(a) = &expr.kind {
            if let HirLValue::Local(id) = &a.target {
                let outer = self.declaring.replace(id.0);
                walk_hir_expr(self, expr);
                self.declaring = outer;
                self.visit_expr_post(expr);
                return;
            }
        }
        walk_hir_expr(self, expr);
        self.visit_expr_post(expr);
    }

    fn visit_expr_post(&mut self, expr: &HirExpr) {
        match &expr.kind {
            // A prefetch reads no value, writes nothing, allocates nothing and
            // runs no user code: there is nothing here to note. Its address
            // expression is reached by the descent like any other child.
            HirExprKind::Prefetch(_) => {}
            HirExprKind::Call(c) => {
                // Moved when the callee keeps the argument past the call: a
                // sync `own` param, or ANY param of an `async` callee (captured
                // by value into the coroutine frame the `Future` owns, past the
                // dispatch — the reading the escape pass takes via
                // `retains_arg_async`, which drop_insertion must not diverge
                // from). A strong-refcounted argument is co-owned, not moved
                // (rides `refcount_balance`'s inc-per-alias, like the `EnumCtor`
                // payload below), so only a sync `own` move consumes it.
                for (i, a) in c.args.iter().enumerate() {
                    if let HirExprKind::Local(id) = a.kind {
                        let moved = if a.ty.is_strong_refcounted() {
                            self.facts.retains_arg(&c.target, i)
                        } else {
                            self.facts.retains_arg_async(&c.target, i)
                        };
                        if moved {
                            self.moved.insert(id);
                        }
                    }
                }
            }
            // `new Class(args)` at any tier. The constructor is a callee like
            // any other: a value parameter it parks in a field outlives the
            // call, and from then on the object's teardown releases it. A
            // scope-exit free of the source local too would double-free — the
            // same reasoning as the `own`-argument move above, asked of the
            // constructor rather than of a free function.
            //
            // All four tiers answer alike because the question is what the
            // constructor does with the argument, not where the object it
            // builds happens to live; each tier releases its owned fields.
            HirExprKind::HeapAlloc(a)
            | HirExprKind::StackAlloc(a)
            | HirExprKind::SharedAlloc(a) => self.note_ctor_args(a.ty, &a.args),
            HirExprKind::ArenaAlloc(a) => self.note_ctor_args(a.ty, &a.args),
            HirExprKind::Spawn(inner) => {
                if let HirExprKind::Local(id) = inner.kind {
                    self.moved.insert(id);
                }
            }
            // A local moved into an enum payload (`Variant(local)`) is owned
            // by the enum value from then on — its resource is released by
            // the enum's tag-keyed `DropEnumPayload`. The escape pass keeps
            // the value heap-resident (`escape::collector` marks the same
            // `EnumCtor` payload args), so the enum owns it; a scope-exit
            // free of the source local too would double-free that object /
            // string. Mirrors the `own`-arg and store-into-place moves.
            //
            // Exception — a strong-refcounted (`Shared` / `Nullable<Shared>`)
            // payload is CO-OWNED, not moved: `refcount_balance` raises a
            // `RefcountInc` at this `EnumCtor` and the source keeps its own
            // scope-exit `RefcountDec`, balanced one-for-one against the enum's
            // `DropEnumPayload` dec (the same inc-per-alias policy as a field /
            // array-slot store). Marking it moved here would suppress the
            // source dec and leak the block. Every other payload (owning
            // object, `string`, dynamic array, `Weak`) stays a genuine move.
            HirExprKind::EnumCtor { payload, .. } => {
                for arg in payload {
                    if let HirExprKind::Local(id) = arg.kind {
                        if !arg.ty.is_strong_refcounted() {
                            self.moved.insert(id);
                        }
                    }
                }
            }
            // A local stored into a place that outlives the binding — a
            // field, an array slot, or through a pointer — is moved into
            // that location's owner. The escape pass keeps such a value
            // heap-resident (`escape::arena::escape::handle_assign` marks
            // the same `Field` / `Index` / `Deref` targets), so the
            // destination owns it; a scope-exit free here too would
            // double-free.
            HirExprKind::Assign(a)
                if matches!(
                    a.target,
                    HirLValue::Field { .. } | HirLValue::Index { .. } | HirLValue::Deref(_)
                ) =>
            {
                if let HirExprKind::Local(id) = a.value.kind {
                    self.moved.insert(id);
                }
            }
            // Not an ownership-transferring position for a source local: a
            // scope-exit free of the local is still correct here (nothing
            // else took over its storage). Covers leaves/reads, operators,
            // casts, allocations and aggregate *literals* (which copy their
            // operands rather than adopt a source local's slot), the
            // conditional-value forms, and the shared/weak transitions
            // (their operand is `Consumed` and excluded from drop-insertion
            // upstream, not here). `Assign(_)` is the non-place assignment
            // (target is a plain local) that the guarded arm above does not
            // match. Enumerated (not `_`) so a NEW `HirExprKind` that moves a
            // local into an outliving location breaks this match and forces a
            // move/no-move decision — the compile-time guard against a
            // double-free (scope-exit free racing the destination's free).
            HirExprKind::IntLiteral(_)
            | HirExprKind::LayoutQuery(_)
            | HirExprKind::FloatLiteral(_)
            | HirExprKind::BoolLiteral(_)
            | HirExprKind::CharLiteral(_)
            | HirExprKind::StringLiteral(_)
            | HirExprKind::NullLiteral
            | HirExprKind::Local(_)
            | HirExprKind::Param(_)
            | HirExprKind::Global(_)
            | HirExprKind::Field(_)
            | HirExprKind::SafeField(_)
            | HirExprKind::Index(_)
            | HirExprKind::ScopedPath { .. }
            | HirExprKind::SelfExpr
            | HirExprKind::ArithBinary(_)
            | HirExprKind::CmpBinary(_)
            | HirExprKind::LogicBinary(_)
            | HirExprKind::BitBinary(_)
            | HirExprKind::RangeBinary(_)
            | HirExprKind::StringConcat { .. }
            | HirExprKind::Unary(_)
            | HirExprKind::MallocArray(_)
            | HirExprKind::StructInit(_)
            | HirExprKind::ArrayInit(_)
            | HirExprKind::HeapArrayInit { .. }
            | HirExprKind::ArrayConcat { .. }
            | HirExprKind::ArrayRepeat { .. }
            | HirExprKind::TupleInit(_)
            | HirExprKind::TupleAccess { .. }
            | HirExprKind::Block(_)
            | HirExprKind::Ternary(_)
            | HirExprKind::Match(_)
            | HirExprKind::MatchType(_)
            | HirExprKind::NullCoalesce(_)
            | HirExprKind::Assign(_)
            | HirExprKind::Compound(_)
            | HirExprKind::IncDec(_)
            | HirExprKind::Deref(_)
            | HirExprKind::ArrayLen(_)
            | HirExprKind::AddrOf(_)
            | HirExprKind::RefcountInc { .. }
            | HirExprKind::RefcountDec { .. }
            | HirExprKind::ShareOwned(_)
            | HirExprKind::TryUnwrapShared(_)
            | HirExprKind::Downgrade(_)
            | HirExprKind::UpgradeWeak(_)
            | HirExprKind::WeakDec(_)
            | HirExprKind::Cast(_)
            | HirExprKind::TypeCheck(_)
            | HirExprKind::AsyncBlock(_)
            | HirExprKind::Await(_)
            | HirExprKind::TaskIsAlive(_)
            | HirExprKind::FutureIsDone(_)
            | HirExprKind::AwaitTimeout(_)
            | HirExprKind::CoroCreate(_)
            | HirExprKind::JoinCreate(_)
            | HirExprKind::Lambda(_)
            | HirExprKind::FnValue(_)
            // A `Closure` literal copies its scalar captures into a fresh
            // environment rather than adopting a source local's storage;
            // `EnvCapture` reads the env in a hoisted body. Neither moves a
            // source local out of this scope.
            | HirExprKind::Closure(_)
            | HirExprKind::EnvCapture(_)
            | HirExprKind::Error => {}
        }
    }
}

/// The **name** an expression ultimately reads, when it names one
/// (`a = c`, `a = xs`, `a = self`, `a = c as T`, `a = *&c`, `a = { …; c }`).
/// Anything else — an allocation, a call, a field read — returns `None`.
///
/// A parameter is a name here, not a gap. Storage a parameter reaches was
/// allocated by the caller, and whether this scope may release it is a fact the
/// caller's convention settles — but only if the parameter has a name for that
/// fact to be filed against. While it had none, `let b = xs` reached nothing to
/// collapse onto, the ledger read `b` as a fresh owner, and the buffer was freed
/// once here and once by the caller. `self` is a parameter too, which is why the
/// receiver id is threaded in rather than the `SelfExpr` arm answering `None`;
/// [`axle_hir_facts::ownership::param::capture::place_root`] resolves the same two
/// spellings to the same two names.
///
/// The wrapper set is [`alias::peel_transparent`], shared with the two
/// sibling classifiers below so all three answer over the same notion of
/// "the same place". Missing a wrapper here makes an aliasing binding look
/// like a fresh owner and registers a second teardown on one allocation.
pub(super) fn peel_to_backed(expr: &HirExpr, self_param: Option<ParamId>) -> Option<Backed> {
    match &alias::peel_transparent(expr).kind {
        HirExprKind::Local(id) => Some(Backed::Local(*id)),
        HirExprKind::Param(id) => Some(Backed::Param(*id)),
        HirExprKind::SelfExpr => self_param.map(Backed::Param),
        _ => None,
    }
}

/// [`peel_to_backed`] narrowed to a local — the question a consumer keyed by
/// `LocalId` asks. One peeler underneath, so the wrapper set cannot differ
/// between "which name is this" and "which local is this".
pub(super) fn peel_to_local(expr: &HirExpr) -> Option<LocalId> {
    match peel_to_backed(expr, None) {
        Some(Backed::Local(id)) => Some(id),
        _ => None,
    }
}

/// `true` when `expr` reads a value **out of a container** through a
/// field or element projection (peeling `Cast`), e.g. `obj.buf` or
/// `arr[i]`. Such a read copies a pointer to storage the container owns,
/// not storage the binding owns: a class's `T[]` / `Weak<T>` field is
/// released by the container's (synthesised) destructor, so a binding
/// initialised from a projection of one already has a releaser and must
/// not register a second scope-exit release of the same backing — that is
/// the double-free `peel_to_local` alone cannot see (it returns `None` for
/// a projection, so the projection binding was wrongly treated as a fresh
/// owner). Does NOT peel through `Local`: a bare `let b = a` re-bind is the
/// `peel_to_local` alias path, handled separately. The transparent wrappers
/// around the projection (`*&obj.buf`, `{ …; obj.buf }`) are stripped by
/// [`alias::peel_transparent`] first, so the projection is recognised through
/// them too.
pub(super) fn init_reads_projection(expr: &HirExpr) -> bool {
    matches!(
        alias::peel_transparent(expr).kind,
        HirExprKind::Field(_) | HirExprKind::SafeField(_) | HirExprKind::Index(_)
    )
}

/// Root of a simple place expression — enough to match a field READ
/// (`let b = self.f`) against a later field STORE (`self.f = …`) of the same
/// field within one function. A complex receiver (`a.b.f`) has no root and
/// is not tracked (the reassignment-ownership promotion then conservatively
/// leaves the aliasing local a non-owner).
#[derive(PartialEq, Eq, Hash, Clone, Copy, Debug)]
pub(crate) enum PlaceRoot {
    /// The method's `self` receiver.
    SelfRecv,
    /// A bare local / parameter receiver.
    Local(u32),
}

/// The root of a receiver place, over the same wrapper set as
/// [`peel_to_local`] — a read key and the store key it must match are both
/// built from this, so they cannot disagree on what counts as a wrapper.
fn receiver_root(expr: &HirExpr) -> Option<PlaceRoot> {
    match &alias::peel_transparent(expr).kind {
        HirExprKind::SelfExpr => Some(PlaceRoot::SelfRecv),
        HirExprKind::Local(id) => Some(PlaceRoot::Local(id.0)),
        _ => None,
    }
}

/// The `(receiver-root, field-index)` key of a field-projection READ
/// (`self.f`, `local.f`), peeling casts. `None` for an element projection
/// (`arr[i]`) or a complex receiver.
pub(super) fn projection_field_key(init: &HirExpr) -> Option<(PlaceRoot, u32)> {
    match &alias::peel_transparent(init).kind {
        HirExprKind::Field(fe) => Some((receiver_root(&fe.receiver)?, fe.index)),
        _ => None,
    }
}

/// The `(receiver-root, field-index)` key of a field-STORE lvalue, matching
/// [`projection_field_key`] of the corresponding read.
pub(super) fn lvalue_field_key(lv: &HirLValue) -> Option<(PlaceRoot, u32)> {
    match lv {
        HirLValue::Field {
            receiver, index, ..
        } => Some((receiver_root(receiver)?, *index)),
        _ => None,
    }
}

/// Collects every `target = src` reassignment between two bare locals
/// reachable in an expression — the top-level `a = c` *and* one nested in
/// a compound expression, an argument, or a value-position block arm — so
/// the single-owner alias defuse is not blind to a reassignment buried
/// below the statement root. A non-local target or a non-peelable RHS is
/// skipped (it cannot collapse a single-owner backing).
#[derive(Default)]
pub(super) struct AssignPairs {
    pub(super) pairs: Vec<(LocalId, LocalId)>,
}

impl HirVisit for AssignPairs {
    fn visit_expr(&mut self, expr: &HirExpr) {
        if let HirExprKind::Assign(assign) = &expr.kind {
            if let (Some(target), Some(src)) =
                (assign.target.as_local(), peel_to_local(&assign.value))
            {
                self.pairs.push((target, src));
            }
        }
        walk_hir_expr(self, expr);
    }
}

#[cfg(test)]
mod exit_escape_tests {
    use super::*;
    use axle_common::OwnershipKind;
    use axle_diagnostics::Span;
    use axle_hir::{CallEffect, HirCallExpr, HirNodeId, HirType};

    fn local(id: u32) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(id),
            Span::dummy(),
            HirType::HeapOwned(Box::new(HirType::I8)),
            HirExprKind::Local(LocalId::new(id)),
        )
    }

    /// `f(arg)` calling `FunctionId(0)`; `arg` is its only parameter.
    fn call_fn0(arg: HirExpr) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(100),
            Span::dummy(),
            HirType::String,
            HirExprKind::Call(HirCallExpr {
                target: HirCallTarget::Function(axle_hir::FunctionId::new(0)),
                args: vec![arg],
                callee_span: Span::dummy(),
                effect: CallEffect::default(),
            }),
        )
    }

    #[test]
    fn test_collect_exit_escaping_prunes_borrowed_fn_arg() {
        // `return f(buf)` where `buf` is a borrowed param: the fresh
        // `string` can't alias `buf`, so it is pruned (stays freeable).
        let facts = OwnershipFacts::from_tables(vec![vec![OwnershipKind::Borrowed]], Vec::new());
        let escaping = collect_exit_escaping_locals(&call_fn0(local(7)), &facts);
        assert!(!escaping.contains(&LocalId::new(7)));
    }

    #[test]
    fn test_collect_exit_escaping_keeps_own_fn_arg() {
        // An `own` param may be handed back by the callee — kept.
        let facts = OwnershipFacts::from_tables(vec![vec![OwnershipKind::Owned]], Vec::new());
        let escaping = collect_exit_escaping_locals(&call_fn0(local(7)), &facts);
        assert!(escaping.contains(&LocalId::new(7)));
    }

    #[test]
    fn test_collect_exit_escaping_keeps_directly_returned_local() {
        // `return buf` — the local IS the value, never freeable.
        let facts = OwnershipFacts::from_tables(Vec::new(), Vec::new());
        let escaping = collect_exit_escaping_locals(&local(7), &facts);
        assert!(escaping.contains(&LocalId::new(7)));
    }
}

#[cfg(test)]
mod ctor_arg_tests {
    use super::*;

    /// The source of `tests/samples/compile_pass/memory/
    /// array_argument_parked_in_a_constructor_field.axle`, minus its header.
    const PARKED_IN_A_CTOR_FIELD: &str = "class Holder {
    pub(file) data : i64[];
    n : i64;

    constructor(xs : i64[], k : i64) {
        if (k > 0) {
            self.data = xs;
            self.n = k;
        } else {
            self.data = xs;
            self.n = 0;
        }
    }
}
fn main() : i32 {
    let a : i64[] = malloc<i64>(4);
    a[0] = 7;
    let h = new Holder(a, 3);
    return h.data[0] as i32 - 7;
}
";

    /// Every allocation node the body carries, as `(class, argument count)`.
    #[derive(Default)]
    struct AllocShapes {
        seen: Vec<(TypeId, usize)>,
    }

    impl HirVisit for AllocShapes {
        fn visit_expr(&mut self, expr: &HirExpr) {
            match &expr.kind {
                HirExprKind::HeapAlloc(a)
                | HirExprKind::StackAlloc(a)
                | HirExprKind::SharedAlloc(a) => self.seen.push((a.ty, a.args.len())),
                HirExprKind::ArenaAlloc(a) => self.seen.push((a.ty, a.args.len())),
                _ => {}
            }
            walk_hir_expr(self, expr);
        }
    }

    /// The local bound to the first `malloc<T>(..)` initialiser in `body`.
    #[derive(Default)]
    struct FirstMallocBinding {
        local: Option<LocalId>,
    }

    impl HirVisit for FirstMallocBinding {
        fn visit_stmt(&mut self, stmt: &HirStmt) {
            if let HirStmtKind::VariableDecl(d) = &stmt.kind {
                if self.local.is_none()
                    && matches!(
                        d.init.as_ref().map(|i| &i.kind),
                        Some(HirExprKind::MallocArray(_))
                    )
                {
                    self.local = Some(d.local);
                }
            }
            walk_hir_stmt(self, stmt);
        }
    }

    /// The sample's guard is only a guard while its constructor survives as a
    /// real allocation node. A straight-line constructor is spliced into the
    /// caller, which turns the field store into an ordinary `Assign` the move
    /// collector already recognises — the sample would then still exit 0 while
    /// exercising none of the constructor reading, and the loss would be
    /// silent. This assertion is the tripwire on that: `main` must still carry
    /// a `new Holder(..)` node with its two arguments attached.
    #[test]
    fn test_the_ctor_sample_still_reaches_codegen_as_an_allocation_with_arguments() {
        let hir = crate::tests::analyze_code(PARKED_IN_A_CTOR_FIELD)
            .expect("the guard program must compile");
        let main = hir
            .functions
            .iter()
            .find(|f| f.name == "main")
            .expect("the guard program declares `main`");
        let mut shapes = AllocShapes::default();
        shapes.visit_block(&main.body);
        assert!(
            shapes.seen.iter().any(|&(_, argc)| argc == 2),
            "`new Holder(a, 3)` was spliced away — the sample no longer \
             exercises the constructor reading: {:?}",
            shapes.seen
        );
    }

    /// The reading itself: the buffer handed to the constructor is moved out,
    /// so no scope-exit `free_array` races `Holder`'s teardown. Without the
    /// `ctor_retains_arg` consult the set is empty here and the sample's
    /// binary double-frees.
    #[test]
    fn test_collect_moved_out_moves_a_buffer_parked_by_a_constructor() {
        let hir = crate::tests::analyze_code(PARKED_IN_A_CTOR_FIELD)
            .expect("the guard program must compile");
        let facts = OwnershipFacts::build(&hir);
        let main = hir
            .functions
            .iter()
            .find(|f| f.name == "main")
            .expect("the guard program declares `main`");
        let mut binding = FirstMallocBinding::default();
        binding.visit_block(&main.body);
        let buf = binding.local.expect("`a` is bound to a `malloc<i64>(4)`");
        assert!(
            moved_out_of(&hir, main, &facts).contains(&buf),
            "the constructor parks `a` in `self.data`, so `a` is moved out"
        );
    }

    /// The other direction, and the one that leaks rather than double-frees:
    /// a rebound local gets no teardown registration (`classify` withholds it),
    /// so nothing releases what its object kept. Moving the argument out here
    /// would suppress the source release and strand the buffer.
    ///
    /// Both buffers must stay in the caller's hands: `a`'s object is rebound
    /// away, and `b`'s is bound by an assignment rather than a declaration —
    /// the same slot, reached by the other spelling.
    #[test]
    fn test_collect_moved_out_keeps_a_buffer_whose_object_is_rebound() {
        let src = "class Holder {
    pub(file) data : i64[];
    n : i64;

    constructor(xs : i64[], k : i64) {
        if (k > 0) {
            self.data = xs;
            self.n = k;
        } else {
            self.data = xs;
            self.n = 0;
        }
    }
}
fn main() : i32 {
    let a : i64[] = malloc<i64>(2);
    let b : i64[] = malloc<i64>(2);
    let h = new Holder(a, 1);
    h = new Holder(b, 1);
    return h.data[0] as i32;
}
";
        let hir = crate::tests::analyze_code(src).expect("the guard program must compile");
        let facts = OwnershipFacts::build(&hir);
        let main = hir
            .functions
            .iter()
            .find(|f| f.name == "main")
            .expect("the guard program declares `main`");
        assert!(
            moved_out_of(&hir, main, &facts).is_empty(),
            "no teardown runs for a rebound object, so neither buffer is moved"
        );
    }

    /// `collect_moved_out` over one function, with the teardown facts resolved
    /// from the program exactly as `run` resolves them.
    fn moved_out_of(
        program: &axle_hir::HirProgram,
        f: &axle_hir::HirFunction,
        facts: &OwnershipFacts,
    ) -> HashSet<LocalId> {
        let destructors: HashSet<TypeId> = axle_hir::TypeIndices::compute(program)
            .destructors
            .keys()
            .copied()
            .collect();
        let rebound_locals = axle_hir_facts::place::writes::written_locals(&f.body);
        collect_moved_out(
            &f.body,
            facts,
            TeardownFacts {
                destructors: &destructors,
                rebound_locals: &rebound_locals,
            },
        )
    }
}

#[cfg(test)]
mod peel_tests {
    use super::*;
    use axle_diagnostics::Span;
    use axle_hir::{HirNodeId, HirType};

    fn ex(kind: HirExprKind) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::HeapOwned(Box::new(HirType::I64)),
            kind,
        )
    }

    /// A local reads as itself — the case that always worked.
    #[test]
    fn test_peel_to_backed_names_a_local() {
        let e = ex(HirExprKind::Local(LocalId::new(3)));
        assert_eq!(
            peel_to_backed(&e, None),
            Some(Backed::Local(LocalId::new(3)))
        );
    }

    /// A parameter is a name, not a gap. While it answered `None`, a
    /// `let b = xs` re-bind found no backing to collapse onto and was granted a
    /// release of the caller's buffer.
    #[test]
    fn test_peel_to_backed_names_a_parameter() {
        let e = ex(HirExprKind::Param(ParamId::new(0)));
        assert_eq!(
            peel_to_backed(&e, None),
            Some(Backed::Param(ParamId::new(0)))
        );
    }

    /// `self` is a parameter, and resolves to the same name the receiver id
    /// denotes — the two spellings must not reach two backings.
    #[test]
    fn test_peel_to_backed_resolves_self_to_the_receiver_parameter() {
        let e = ex(HirExprKind::SelfExpr);
        let recv = ParamId::new(0);
        assert_eq!(peel_to_backed(&e, Some(recv)), Some(Backed::Param(recv)));
        assert_eq!(
            peel_to_backed(&e, None),
            None,
            "with no receiver there is no parameter for `self` to be"
        );
    }

    /// The wrappers are peeled for a parameter exactly as for a local, since
    /// both go through one peeler — `let b = xs as T` aliases too.
    #[test]
    fn test_peel_to_backed_peels_a_cast_over_a_parameter() {
        let inner = ex(HirExprKind::Param(ParamId::new(1)));
        let cast = ex(HirExprKind::Cast(axle_hir::HirCastExpr {
            expr: Box::new(inner),
            to: HirType::I64,
            kind: axle_hir::CastKind::Reinterpret,
            narrowing_fit: Default::default(),
            signedness: Default::default(),
        }));
        assert_eq!(
            peel_to_backed(&cast, None),
            Some(Backed::Param(ParamId::new(1)))
        );
    }

    /// An allocation is nobody's alias — it must stay `None`, or every fresh
    /// buffer would collapse onto whatever name came before it.
    #[test]
    fn test_peel_to_backed_refuses_a_non_place() {
        let e = ex(HirExprKind::NullLiteral);
        assert_eq!(peel_to_backed(&e, None), None);
    }

    /// `peel_to_local` is the same peeler narrowed: a parameter is a name, but
    /// not a *local* one, so the `LocalId`-keyed consumers still see `None`.
    #[test]
    fn test_peel_to_local_narrows_away_a_parameter() {
        assert_eq!(
            peel_to_local(&ex(HirExprKind::Param(ParamId::new(0)))),
            None
        );
        assert_eq!(
            peel_to_local(&ex(HirExprKind::Local(LocalId::new(5)))),
            Some(LocalId::new(5))
        );
    }
}

//! Which locals this body gives away, so this scope does not release them too.
//!
//! # Pipeline role
//!
//! One of `program::collectors`' pre-walks, split out because it is the one
//! that reasons about a *callee*: move or borrow is read off the callee's
//! parameter ownership, and a constructor argument is read off what the class
//! does with it. Its answer seeds the release ledger's withholdings
//! (`ledger::withheld`) before a single claim is filed.
//!
//! # Entry / exit invariants
//!
//! Entry: the body is untouched, so every appearance of a local is one the
//! author wrote. Exit: a local in the set has a *new* owner that releases it;
//! a local absent from it does not. **Conservative towards leaking**: an
//! unknown callee counts as a move, which at worst leaves the value unreleased
//! — never released twice.

use std::collections::{HashMap, HashSet};

use axle_hir::visitor::{walk_hir_expr, walk_hir_stmt, HirVisit};
use axle_hir::{
    FunctionId, HirBlock, HirCallTarget, HirExpr, HirExprKind, HirLValue, HirStmt, HirStmtKind,
    HirType, LocalId, TypeId,
};
use axle_hir_facts::ownership::retention::OwnershipFacts;

use crate::hir_analyses::memory::launch_result::{result_may_borrow_arguments, ResultProofs};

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
pub(in super::super) fn collect_moved_out(
    body: &HirBlock,
    facts: &OwnershipFacts,
    results: ResultProofs<'_>,
    teardown: TeardownFacts<'_>,
) -> HashSet<LocalId> {
    let mut v = MovedOutCollector {
        moved: HashSet::new(),
        facts,
        results,
        teardown,
        declaring: None,
    };
    v.visit_block(body);
    v.moved
}

/// The two facts that decide whether an object's teardown will actually run,
/// read from the same tables `release::stack_dtor_class` reads so the move
/// set and the teardown registration cannot disagree.
#[derive(Clone, Copy)]
pub(in super::super) struct TeardownFacts<'a> {
    /// Classes that have a destructor registered. A class without one releases
    /// no field, so nothing takes over an argument parked in it.
    pub(in super::super) destructors: &'a HashSet<TypeId>,
    /// Locals the body writes after their declaration. A teardown is
    /// registered against the *local*, and `classify` withholds it for a
    /// rebound one — so nothing releases what that object holds either.
    pub(in super::super) rebound_locals: &'a HashSet<LocalId>,
    /// The classes whose instances are a registry index rather than storage
    /// ([`axle_hir::HirProgram::stdlib_handle_teardowns`]). Passing one is a
    /// copy of that index, so no argument position moves it.
    pub(in super::super) handle_classes: &'a HashMap<TypeId, FunctionId>,
}

struct MovedOutCollector<'a> {
    moved: HashSet<LocalId>,
    facts: &'a OwnershipFacts,
    /// What a call's result hands its consumer — read to tell an `async`
    /// argument the frame takes over from one it leaves with the caller.
    results: ResultProofs<'a>,
    teardown: TeardownFacts<'a>,
    /// The local this allocation is being bound to, when the site is a
    /// declaration's initialiser.
    declaring: Option<LocalId>,
}

impl MovedOutCollector<'_> {
    /// `true` when `ty` names a stdlib handle class — an `i64` registry index,
    /// which every position copies rather than moves.
    fn is_handle_class(&self, ty: &HirType) -> bool {
        ty.sole_owned_class_id()
            .is_some_and(|id| self.teardown.handle_classes.contains_key(&id))
    }

    /// `true` when the call through `target` keeps argument `index`, of type
    /// `ty`, past the call: a sync `own` param, or a param of an `async` callee
    /// captured by value into the coroutine frame the `Future` owns. The async
    /// capture is [`OwnershipFacts::retains_arg_async`], the reading the escape
    /// pass takes; below, the frame is shown not to take over the argument when
    /// its result may name it.
    ///
    /// Two kinds answer the narrower `retains_arg` instead, because what the
    /// frame captures is a **copy of a scalar**: the storage behind it gained
    /// no owner and the caller lost none. A strong-refcounted argument is
    /// co-owned; a handle class is an `i64` registry index. Reading either as
    /// moved gives the slot to nobody — the caller withholds, the callee never
    /// adopts.
    ///
    /// An `async` callee whose result may name storage an argument owns takes
    /// that argument over no more than a sync one does: the frame would release
    /// the object under the alias it resolved to. The argument stays with the
    /// caller — the frame files no drop for it
    /// ([`crate::hir_passes::concurrency::async_lowering`] reads the same
    /// predicate) — so the caller must not withhold its release here.
    ///
    /// The refinement touches the **async-only** capture alone. A parameter the
    /// callee declares `own` keeps its argument as it always did, sync or async
    /// (`retains_arg` is the rung that says so), because the callee's body
    /// releases what it took.
    fn call_keeps_arg(
        &self,
        call: &HirExpr,
        target: &HirCallTarget,
        index: usize,
        ty: &HirType,
    ) -> bool {
        if ty.is_strong_refcounted() || self.is_handle_class(ty) {
            return self.facts.retains_arg(target, index);
        }
        let kept = self.facts.retains_arg_async(target, index);
        if !kept || self.facts.retains_arg(target, index) {
            return kept;
        }
        !self.result_may_borrow_arguments(call)
    }

    /// `true` when the value `call` resolves to may name storage one of its
    /// arguments owns, read off the call's own result type and the proof it
    /// hands a fresh value over.
    fn result_may_borrow_arguments(&self, call: &HirExpr) -> bool {
        result_may_borrow_arguments(&call.ty, self.results.launched_hands_over(call))
    }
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

    fn note_ctor_args(&mut self, alloc: &HirExpr) {
        let Some(class) = alloc.allocation_ctor_type() else {
            return;
        };
        if !self.teardown_will_run(class) {
            return;
        }
        for arg in self.facts.allocation_ctor_args(alloc) {
            let HirExprKind::Local(id) = arg.value.kind else {
                continue;
            };
            if arg.value.ty.is_strong_refcounted() {
                continue;
            }
            if arg.retains() {
                self.moved.insert(id);
            }
        }
    }
}

impl HirVisit for MovedOutCollector<'_> {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        if let HirStmtKind::VariableDecl(d) = &stmt.kind {
            let outer = self.declaring.replace(d.local);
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
                let outer = self.declaring.replace(*id);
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
            HirExprKind::Prefetch(_) => {}
            HirExprKind::Call(c) => {
                for (i, a) in c.args.iter().enumerate() {
                    if let HirExprKind::Local(id) = a.kind {
                        if self.call_keeps_arg(expr, &c.target, i, &a.ty) {
                            self.moved.insert(id);
                        }
                    }
                }
            }
            // `new Class(args)` at any tier: a value parameter parked in a field
            // outlives the call, so a scope-exit free of the source would
            // double-free — the `own`-argument rule, independent of where the
            // object lives.
            HirExprKind::HeapAlloc(_)
            | HirExprKind::StackAlloc(_)
            | HirExprKind::SharedAlloc(_) => self.note_ctor_args(expr),
            HirExprKind::ArenaAlloc(_) => self.note_ctor_args(expr),
            // An argument handed to the task (or left open for it) is the
            // worker's to release; codegen reads the same stamp.
            HirExprKind::Spawn(spawn) => {
                if let HirExprKind::Local(id) = spawn.call.kind {
                    self.moved.insert(id);
                }
                for (index, arg) in spawn.launch_args().iter().enumerate() {
                    if let HirExprKind::Local(id) = arg.kind {
                        if spawn.arg_handover(index).frame_gives_up() {
                            self.moved.insert(id);
                        }
                    }
                }
            }
            // A local moved into an enum payload is owned by the enum value and
            // released by its `DropEnumPayload`; the escape pass keeps it
            // heap-resident, so a scope-exit free of the source would
            // double-free.
            //
            // Exception — a strong-refcounted (`Shared`) payload is co-owned,
            // not moved: `refcount_balance` raises an inc at this `EnumCtor` and
            // the source keeps its dec, balanced against the enum's
            // `DropEnumPayload`; marking it moved leaks.
            HirExprKind::EnumCtor { payload, .. } => {
                for arg in payload {
                    if let HirExprKind::Local(id) = arg.kind {
                        if !arg.ty.is_strong_refcounted() {
                            self.moved.insert(id);
                        }
                    }
                }
            }
            // A local stored into a place that outlives the binding (a field,
            // an array slot, through a pointer) is owned by that location; the
            // escape pass keeps it heap-resident, so a scope-exit free here too
            // would double-free.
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
            // Not an ownership-transferring position for a source local, so a
            // scope-exit free stays correct. Enumerated (not `_`) so a new
            // variant that moves a local outliving its binding breaks this
            // match.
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
            | HirExprKind::HandleIsDone(_)
            | HirExprKind::HandleIsAlive(_)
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

#[cfg(test)]
mod ctor_arg_tests {
    use axle_hir::TypeIndices;
    use axle_hir_facts::ownership::strings::OwnedStringProducers;

    use super::*;
    use crate::hir_analyses::memory::launch_result::CalleeVerdicts;
    use crate::tests;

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
    let mut a : i64[] = malloc<i64>(4);
    a[0] = 7;
    let mut h = new Holder(a, 3);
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
        let hir =
            tests::analyze_code(PARKED_IN_A_CTOR_FIELD).expect("the guard program must compile");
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
    /// constructor-argument verdict the set is empty here and the
    /// sample's binary double-frees.
    #[test]
    fn test_collect_moved_out_moves_a_buffer_parked_by_a_constructor() {
        let hir =
            tests::analyze_code(PARKED_IN_A_CTOR_FIELD).expect("the guard program must compile");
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
    let mut a : i64[] = malloc<i64>(2);
    let mut b : i64[] = malloc<i64>(2);
    let mut h = new Holder(a, 1);
    h = new Holder(b, 1);
    return h.data[0] as i32;
}
";
        let hir = tests::analyze_code(src).expect("the guard program must compile");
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
        let destructors: HashSet<TypeId> = TypeIndices::compute(program)
            .destructors
            .keys()
            .copied()
            .collect();
        let rebound_locals = axle_hir::collect_binding_writes(&f.body).locals;
        let strings = OwnedStringProducers::build(program);
        let callees = CalleeVerdicts::new(program, HashSet::new());
        collect_moved_out(
            &f.body,
            facts,
            ResultProofs {
                ownership: facts,
                strings: &strings,
                callees: &callees,
            },
            TeardownFacts {
                destructors: &destructors,
                rebound_locals: &rebound_locals,
                handle_classes: &program.stdlib_handle_teardowns,
            },
        )
    }
}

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
//! a local absent from it does not.
//!
//! **Conservative towards leaking**: an unknown callee counts as a move, which
//! at worst leaves the value unreleased — never released twice.

use std::collections::{HashMap, HashSet};

use axle_hir::visitor::{walk_hir_block, walk_hir_expr, walk_hir_stmt, HirVisit};
use axle_hir::{
    HirBlock, HirExpr, HirExprKind, HirLValue, HirNodeId, HirStmt, HirStmtKind, LocalId, TypeId,
};
use axle_sema_kernel::ownership::decide::DepartureKind;

use super::call_moves::CallMoves;
use super::departure_kinds::{handed_over_kind, stored_into_kind, DepartureKinds};

/// The locals a body gives away, split by how they leave.
#[derive(Debug, Default)]
pub(in super::super) struct MovedLocals {
    /// Every local moved out of its scope.
    pub(in super::super) all: HashSet<LocalId>,
    /// The locals of [`Self::all`] that leave **only** as an argument of a call
    /// the statement evaluates unconditionally, and never through a store, a
    /// spawn, an enum payload, a constructor or a deferred body. Each
    /// such departure is one the walk sees, so a value stored into the name
    /// afterwards can be given its release back (`bindings::hand_release`);
    /// a departure the walk cannot see would release that value twice.
    pub(in super::super) rebindable: HashSet<LocalId>,
    /// The locals of [`Self::all`] that leave **only** as a call argument, each
    /// in code the walk reads in place: on a spine or off it, but never inside
    /// a deferred body. A drop flag can mark every such departure where it
    /// happens (`bindings::flag_in_place`).
    pub(in super::super) flaggable: HashSet<LocalId>,
    /// Where each local goes, as the kernel's departure kinds, in the order the
    /// body reaches them. Beside [`Self::all`] rather than inside it: a launch
    /// that hands over the object a field chain reads leaves that object's
    /// release to the task without taking it out of the set the ledger
    /// withholds.
    pub(in super::super) kinds: DepartureKinds,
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
pub(in super::super) fn collect_moved_out(
    body: &HirBlock,
    calls: CallMoves<'_>,
    teardown: TeardownFacts<'_>,
) -> MovedLocals {
    let mut v = MovedOutCollector {
        moved: HashSet::new(),
        moved_beyond_calls: HashSet::new(),
        call_departures: HashMap::new(),
        seen_call_departures: HashMap::new(),
        spine_departures: HashMap::new(),
        unseen_depth: 0,
        kinds: DepartureKinds::default(),
        calls,
        teardown,
        declaring: None,
    };
    v.visit_block(body);
    v.finish()
}

/// The two facts that decide whether an object's teardown will actually run,
/// read from the same tables `release::lookup::stack_dtor_class` reads so the move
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
}

struct MovedOutCollector<'a> {
    moved: HashSet<LocalId>,
    /// The locals moved by anything other than a call argument.
    moved_beyond_calls: HashSet<LocalId>,
    /// How many call-argument departures each local has in the whole body.
    call_departures: HashMap<LocalId, usize>,
    /// How many of those sit outside every deferred body.
    seen_call_departures: HashMap<LocalId, usize>,
    /// How many of those sit on the spine of a statement the walk reads.
    spine_departures: HashMap<LocalId, usize>,
    /// How deep the visit is inside a statement the drop-insertion walk does
    /// not read in place (a deferred one, scheduled onto the exits instead): a
    /// departure there is counted but never on a spine.
    unseen_depth: usize,
    kinds: DepartureKinds,
    calls: CallMoves<'a>,
    teardown: TeardownFacts<'a>,
    /// The local this allocation is being bound to, when the site is a
    /// declaration's initialiser.
    declaring: Option<LocalId>,
}

impl MovedOutCollector<'_> {
    /// Close the visit: the moved set, and the part of it only calls move.
    fn finish(self) -> MovedLocals {
        let only_by_calls = |counted: &HashMap<LocalId, usize>| -> HashSet<LocalId> {
            self.moved
                .iter()
                .copied()
                .filter(|local| !self.moved_beyond_calls.contains(local))
                .filter(|local| self.call_departures.get(local) == counted.get(local))
                .collect()
        };
        let rebindable = only_by_calls(&self.spine_departures);
        let flaggable = only_by_calls(&self.seen_call_departures);
        MovedLocals {
            all: self.moved,
            rebindable,
            flaggable,
            kinds: self.kinds,
        }
    }

    /// Record a departure that is not a call argument.
    fn move_beyond_calls(&mut self, local: LocalId, kind: DepartureKind<HirNodeId>) {
        self.moved.insert(local);
        self.moved_beyond_calls.insert(local);
        self.kinds.note(local, kind);
    }

    /// Count the departures on the spine of `expr`, a statement or a block
    /// tail the walk reads — unless the visit is inside a body it does not.
    fn count_spine(&mut self, expr: &HirExpr) {
        if self.unseen_depth > 0 {
            return;
        }
        for local in self.calls.spine_moves(expr) {
            *self.spine_departures.entry(local).or_default() += 1;
        }
    }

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

    /// Note the arguments of a `new Class(args)` site that the constructor
    /// keeps past the call.
    ///
    /// A strong-refcounted argument is **co-owned, not moved**: storing it in
    /// a field raises a `RefcountInc` (`refcount_balance`) and the source
    /// local keeps its own scope-exit dec, balanced against the object's
    /// teardown dec. Marking it moved would suppress the source dec and leak
    /// the block — the same exclusion the `EnumCtor` payload arm makes, and
    /// for the same reason.
    fn note_ctor_args(&mut self, alloc: &HirExpr) {
        let Some(class) = alloc.allocation_ctor_type() else {
            return;
        };
        if !self.teardown_will_run(class) {
            return;
        }
        let facts = self.calls.facts;
        for arg in facts.allocation_ctor_args(alloc) {
            let HirExprKind::Local(id) = arg.value.kind else {
                continue;
            };
            if arg.value.ty.is_strong_refcounted() {
                continue;
            }
            if arg.retains() {
                self.move_beyond_calls(id, DepartureKind::Field);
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
        if let HirStmtKind::Expression(expr) = &stmt.kind {
            self.count_spine(expr);
        }
        // A deferred statement is scheduled onto the exits, not walked where it
        // is written.
        let deferred = matches!(stmt.kind, HirStmtKind::Defer(_));
        if deferred {
            self.unseen_depth += 1;
        }
        walk_hir_stmt(self, stmt);
        if deferred {
            self.unseen_depth -= 1;
        }
    }

    /// A block's tail is a statement the walk reads too: a store parked there is
    /// lifted into the statement list, and any other tail is noted in place.
    fn visit_block(&mut self, block: &HirBlock) {
        if let Some(result) = &block.result {
            self.count_spine(result);
        }
        walk_hir_block(self, block);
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
            HirExprKind::Call(_) => {
                for id in self.calls.moved_arguments(expr) {
                    self.moved.insert(id);
                    self.kinds.note(id, DepartureKind::OwnParam);
                    *self.call_departures.entry(id).or_default() += 1;
                    if self.unseen_depth == 0 {
                        *self.seen_call_departures.entry(id).or_default() += 1;
                    }
                }
            }

            // `new Class(args)` at any tier: a value parameter parked in a field
            // outlives the call, so a scope-exit free of the source would
            // double-free — the `own`-argument rule, independent of where the
            // object lives.
            HirExprKind::HeapAlloc(_)
            | HirExprKind::StackAlloc(_)
            | HirExprKind::SharedAlloc(_)
            | HirExprKind::ArenaAlloc(_) => self.note_ctor_args(expr),

            // An argument handed to the task (or left open for it) is the
            // worker's to release; codegen reads the same stamp.
            HirExprKind::Spawn(spawn) => {
                if let HirExprKind::Local(id) = spawn.call.kind {
                    self.move_beyond_calls(id, DepartureKind::Launch);
                }
                for (index, arg) in spawn.launch_args().iter().enumerate() {
                    let handover = spawn.arg_handover(index);
                    if let HirExprKind::Local(id) = arg.kind {
                        if handover.frame_gives_up() {
                            self.move_beyond_calls(id, handed_over_kind(handover));
                        }
                    }
                }
                for (root, _) in spawn.handed_roots() {
                    self.kinds.note(root, DepartureKind::Launch);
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
                            self.move_beyond_calls(id, DepartureKind::Field);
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
                // Seen through the wrappers that name the same storage: a buffer
                // stored into a `T | null` field arrives as `a as T | null`, and
                // reading only a bare local left the scope releasing storage the
                // field's owner releases too.
                if let Some(id) = a.value.peel_to_local() {
                    self.move_beyond_calls(id, stored_into_kind(&a.target));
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
            | HirExprKind::NewArray(_)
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
mod support {
    use axle_hir::{HirFunction, HirProgram, TypeIndices};
    use axle_hir_facts::ownership::retention::OwnershipFacts;
    use axle_hir_facts::ownership::strings::OwnedStringProducers;

    use super::*;
    use crate::hir_analyses::memory::launch_result::{CalleeVerdicts, ResultProofs};

    /// `collect_moved_out` over one function, with the teardown facts resolved
    /// from the program exactly as `run` resolves them.
    pub(super) fn moved_locals_of(
        program: &HirProgram,
        f: &HirFunction,
        facts: &OwnershipFacts,
    ) -> MovedLocals {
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
            CallMoves {
                facts,
                results: ResultProofs {
                    ownership: facts,
                    strings: &strings,
                    callees: &callees,
                },
                handle_classes: &program.stdlib_handle_teardowns,
            },
            TeardownFacts {
                destructors: &destructors,
                rebound_locals: &rebound_locals,
            },
        )
    }

    /// The locals the body moves out, whichever way.
    pub(super) fn moved_out_of(
        program: &HirProgram,
        f: &HirFunction,
        facts: &OwnershipFacts,
    ) -> HashSet<LocalId> {
        moved_locals_of(program, f, facts).all
    }
}

#[cfg(test)]
mod ctor_arg_tests {
    use axle_hir_facts::ownership::retention::OwnershipFacts;

    use super::support::moved_out_of;
    use super::*;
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
    let mut a : i64[] = new i64[4];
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

    /// The local bound to the first `new T[..]` initialiser in `body`.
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
                        Some(HirExprKind::NewArray(_))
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
        let buf = binding.local.expect("`a` is bound to a `new i64[4]`");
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
    let mut a : i64[] = new i64[2];
    let mut b : i64[] = new i64[2];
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
}

#[cfg(test)]
mod call_site_tests {
    use axle_hir::HirNodeId;
    use axle_hir_facts::ownership::retention::OwnershipFacts;
    use axle_sema_kernel::ownership::decide::DepartureKind;

    use super::support::{moved_locals_of, moved_out_of};
    use crate::tests;

    /// The names of the locals of `function` in `source` that the move collector
    /// gives away, in the function's own local order.
    fn moved_out_names(source: &str, function: &str) -> Vec<String> {
        let program = tests::analyze_code_uninlined(source);
        let facts = OwnershipFacts::build(&program);
        let f = program
            .functions
            .iter()
            .find(|f| f.name == function)
            .expect("the fixture declares the function");
        let moved = moved_out_of(&program, f, &facts);
        f.locals
            .iter()
            .filter(|local| moved.contains(&local.id))
            .map(|local| local.name.clone())
            .collect()
    }

    /// The names of the locals of `function` in `source` that leave only as the
    /// argument of a call on a statement's spine, in the function's own order.
    fn rebindable_names(source: &str, function: &str) -> Vec<String> {
        let program = tests::analyze_code_uninlined(source);
        let facts = OwnershipFacts::build(&program);
        let f = program
            .functions
            .iter()
            .find(|f| f.name == function)
            .expect("the fixture declares the function");
        let moved = moved_locals_of(&program, f, &facts);
        f.locals
            .iter()
            .filter(|local| moved.rebindable.contains(&local.id))
            .map(|local| local.name.clone())
            .collect()
    }

    /// The callee every rebind case hands its argument to.
    const OWN_SINK: &str = "fn sink(own xs : i64[]) : void {}
fn probe(own xs : i64[]) : i64 {
    return xs[0];
}
";

    /// A move on a statement of its own, then a store into the name, is one the
    /// walk sees end to end.
    #[test]
    fn test_collect_moved_out_a_statement_call_move_is_rebindable() {
        let source = format!(
            "{OWN_SINK}fn caller() : i64 {{
    let mut a : i64[] = new i64[4];
    a[0] = 5;
    sink(a);
    a = new i64[4];
    return 0;
}}
"
        );
        assert_eq!(rebindable_names(&source, "caller"), vec!["a".to_string()]);
    }

    /// A call nested in a branch's condition runs on a path the statement does
    /// not fix, so the walk cannot see the move: the name is not rebindable.
    #[test]
    fn test_collect_moved_out_a_call_in_a_condition_is_not_rebindable() {
        let source = format!(
            "{OWN_SINK}fn caller(n : i64) : i64 {{
    let mut a : i64[] = new i64[4];
    a[0] = 5;
    if (n > 0 && probe(a) > 0) {{
        return 1;
    }}
    return 0;
}}
"
        );
        assert!(rebindable_names(&source, "caller").is_empty());
    }

    /// A name that also leaves through a field store has a departure no rebind
    /// may be reasoned across.
    #[test]
    fn test_collect_moved_out_a_call_move_plus_a_field_store_is_not_rebindable() {
        let source = format!(
            "{OWN_SINK}class Keeper {{
    pub(file) data : i64[] | null;

    constructor() {{}}
}}
fn park(mut s : Keeper) : i64 {{
    let mut a : i64[] = new i64[4];
    a[0] = 6;
    sink(a);
    a = new i64[4];
    s.data = a;
    return 0;
}}
"
        );
        assert!(rebindable_names(&source, "park").is_empty());
    }

    /// An `own` parameter takes the buffer its caller passed, so the caller's
    /// release is given up and the local is in the moved set.
    #[test]
    fn test_collect_moved_out_moves_a_local_passed_to_an_own_parameter() {
        let names = moved_out_names(
            "fn sink(own xs : i64[]) : i64 {
    return xs[0];
}
fn caller() : i64 {
    let mut a : i64[] = new i64[4];
    a[0] = 5;
    return sink(a);
}
",
            "caller",
        );
        assert_eq!(names, vec!["a".to_string()]);
    }

    /// A borrowed parameter reads the buffer and keeps nothing, so the caller
    /// still owes the release.
    #[test]
    fn test_collect_moved_out_keeps_a_local_passed_to_a_borrowed_parameter() {
        let names = moved_out_names(
            "fn peek(xs : i64[]) : i64 {
    return xs[0];
}
fn caller() : i64 {
    let mut a : i64[] = new i64[4];
    a[0] = 5;
    return peek(a);
}
",
            "caller",
        );
        assert!(names.is_empty(), "{names:?}");
    }

    /// The move follows the argument's position, not the call: only the `own`
    /// slot takes its buffer, so the borrowed first argument stays with the caller.
    #[test]
    fn test_collect_moved_out_follows_the_argument_position_not_the_call() {
        let names = moved_out_names(
            "fn pick(xs : i64[], own ys : i64[]) : i64 {
    return xs[0] + ys[0];
}
fn caller() : i64 {
    let mut a : i64[] = new i64[4];
    let mut b : i64[] = new i64[4];
    a[0] = 1;
    b[0] = 2;
    return pick(a, b);
}
",
            "caller",
        );
        assert_eq!(names, vec!["b".to_string()]);
    }

    /// A returned local is handed to the caller, which takes the release; a return
    /// is not a move out of this scope.
    #[test]
    fn test_collect_moved_out_leaves_a_returned_local_alone() {
        let names = moved_out_names(
            "fn make(n : i64) : i64[] {
    let mut a : i64[] = new i64[n];
    a[0] = 3;
    return a;
}
",
            "make",
        );
        assert!(names.is_empty(), "{names:?}");
    }

    /// A store into a field outlives the binding, so the stored local is moved.
    #[test]
    fn test_collect_moved_out_moves_a_local_stored_into_a_field() {
        let names = moved_out_names(
            "class Keeper {
    pub(file) data : i64[] | null;

    constructor() {}
}
fn park(mut s : Keeper) : i64 {
    let mut a : i64[] = new i64[4];
    a[0] = 6;
    s.data = a;
    return 0;
}
",
            "park",
        );
        assert_eq!(names, vec!["a".to_string()]);
    }

    /// `let b = a` gives the buffer a second name over one backing. The rename
    /// does not hand the buffer away, so the first name keeps its release.
    #[test]
    fn test_collect_moved_out_leaves_a_declaration_alias_alone() {
        let names = moved_out_names(
            "fn alias() : i64 {
    let mut a : i64[] = new i64[4];
    a[0] = 7;
    let b : i64[] = a;
    return b[0];
}
",
            "alias",
        );
        assert!(names.is_empty(), "{names:?}");
    }

    /// A constructor that only reads its argument keeps nothing, so the buffer
    /// stays with the caller.
    #[test]
    fn test_collect_moved_out_keeps_a_buffer_a_constructor_only_reads() {
        let names = moved_out_names(
            "class Peeker {
    pub(file) n : i64;

    constructor(xs : i64[]) {
        self.n = xs[0];
    }
}
fn readPeeker() : i64 {
    let mut a : i64[] = new i64[4];
    a[0] = 9;
    let r : Peeker = new Peeker(a);
    return r.n;
}
",
            "readPeeker",
        );
        assert!(names.is_empty(), "{names:?}");
    }

    /// How the move collector says the local `name` of `function` in `source`
    /// leaves the frame, when it leaves one way.
    fn departure_of(source: &str, function: &str, name: &str) -> Option<DepartureKind<HirNodeId>> {
        let program = tests::analyze_code_uninlined(source);
        let facts = OwnershipFacts::build(&program);
        let f = program
            .functions
            .iter()
            .find(|f| f.name == function)
            .expect("the fixture declares the function");
        let local = f
            .locals
            .iter()
            .find(|local| local.name == name)
            .expect("the fixture declares the local");
        moved_locals_of(&program, f, &facts).kinds.sole(local.id)
    }

    #[test]
    fn test_departure_kinds_a_local_passed_to_an_own_parameter_is_an_own_param() {
        let source = format!(
            "{OWN_SINK}fn caller() : i64 {{
    let mut a : i64[] = new i64[4];
    sink(a);
    return 0;
}}
"
        );
        assert_eq!(
            departure_of(&source, "caller", "a"),
            Some(DepartureKind::OwnParam)
        );
    }

    #[test]
    fn test_departure_kinds_a_local_stored_into_a_field_is_a_field() {
        let source = "class Keeper {
    pub(file) data : i64[] | null;

    constructor() {}
}
fn park(mut s : Keeper) : i64 {
    let mut a : i64[] = new i64[4];
    s.data = a;
    return 0;
}
";
        assert_eq!(
            departure_of(source, "park", "a"),
            Some(DepartureKind::Field)
        );
    }

    #[test]
    fn test_departure_kinds_a_local_launched_with_is_a_launch() {
        let source = "fn sum(a : i32[]) : i32 {
    return a[0];
}
fn start(n : i32) : Future<i32> {
    let mut a : i32[] = new i32[n];
    return spawn sum(a);
}
";
        assert_eq!(
            departure_of(source, "start", "a"),
            Some(DepartureKind::Launch)
        );
    }

    #[test]
    fn test_departure_kinds_a_local_that_stays_has_no_departure() {
        let source = "fn peek(xs : i64[]) : i64 {
    return xs[0];
}
fn caller() : i64 {
    let mut a : i64[] = new i64[4];
    return peek(a);
}
";
        assert_eq!(departure_of(source, "caller", "a"), None);
    }
}

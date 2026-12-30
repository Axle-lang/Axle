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

use axle_hir_core::ids::{LocalId, TypeId};

use axle_hir::expr::HirExpr;
use axle_hir::stmt::{HirBlock, HirSuperCall};
use axle_hir::visitor::HirVisit;

use super::call_moves::CallMoves;
use super::departure_doors::{DepartureDoors, Door};
use super::door_tally::{DoorReach, DoorTally, ObjectTeardown};
use crate::hir_passes::memory::drop_insertion::program::callee_returns::CalleeReturns;

mod held_by_literals;
mod walk;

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
    /// The locals that leave **only** through doors the walk can mark
    /// (`bindings::departure_doors`), each in code the walk reads in place: on
    /// a spine or off it, but never inside a deferred body, a closure or
    /// a launch. A drop flag can mark every such departure
    /// where it happens (`bindings::flag_in_place`). A `share` operand is one
    /// of these doors though its name is not in [`Self::all`]: the transition
    /// withholds it, and a flag answers for that too.
    pub(in super::super) flaggable: HashSet<LocalId>,
    /// How many times each door is passed: the departures the walk must reach,
    /// door by door, for a name it flags.
    pub(in super::super) doors: HashMap<Door, usize>,
}

/// Collect every local that is *moved out* of its scope — passed to an
/// `own` parameter of a call, stored into a field / array slot / through
/// a pointer, or spawned. Its new owner is responsible for freeing it, so
/// a `Shared.try_unwrap` recovery, a heap array buffer, or a `Call`-init
/// owned object in this set must be skipped by the scope-exit drop to
/// avoid a double-free.
///
/// Move vs borrow is read off the callee's parameter ownership
/// (`CallMoves`, over the ownership facts): an argument to an **`own`** param
/// is a move; to a **borrowed** param or method receiver it is not — so a
/// `let m = make(); m.use();` binding stays freeable here. An unknown
/// callee (constructor / builtin / lambda / import — no param list) is
/// conservatively treated as a move, which at worst leaks (memory-safe).
pub(in super::super) fn collect_moved_out(
    body: &HirBlock,
    sources: MoveSources<'_>,
    rebound_locals: &HashSet<LocalId>,
) -> MovedLocals {
    let MoveSources { doors, results } = sources;
    let teardown = TeardownFacts {
        destructors: doors.destructors,
        rebound_locals,
    };
    let mut v = MovedOutCollector {
        moved: HashSet::new(),
        moved_beyond_calls: HashSet::new(),
        call_departures: HashMap::new(),
        spine_departures: HashMap::new(),
        doors_left_by: DoorTally::default(),
        doors_here: HashSet::new(),
        unlisted: HashSet::new(),
        unseen_depth: 0,
        opaque_depth: 0,
        calls: doors.calls,
        doors,
        results,
        teardown,
        declaring: None,
        held_by: HashMap::new(),
        declared_in: HashMap::new(),
        open_block: BlockSerial::default(),
        blocks_opened: BlockSerial::default(),
    };
    v.visit_block(body);
    v.finish()
}

/// The program tables that say which locals a body gives away.
#[derive(Clone, Copy)]
pub(in super::super) struct MoveSources<'a> {
    /// The operand slots a value leaves by.
    pub(in super::super) doors: DepartureDoors<'a>,
    /// Which arguments the result of a call may be.
    pub(in super::super) results: CalleeReturns<'a>,
}

/// The two facts that decide whether an object's teardown will actually run,
/// read from the same tables `release::lookup::stack_dtor_class` reads so the move
/// set and the teardown registration cannot disagree.
#[derive(Clone, Copy)]
struct TeardownFacts<'a> {
    /// Classes that have a destructor registered. A class without one releases
    /// no field, so nothing takes over an argument parked in it.
    destructors: &'a HashSet<TypeId>,
    /// Locals the body writes after their declaration. A teardown is
    /// registered against the *local*, and `classify` withholds it for a
    /// rebound one — so nothing releases what that object holds either.
    rebound_locals: &'a HashSet<LocalId>,
}

struct MovedOutCollector<'a> {
    moved: HashSet<LocalId>,
    /// The locals moved by anything other than a call argument.
    moved_beyond_calls: HashSet<LocalId>,
    /// How many call-argument departures each local has in the whole body.
    call_departures: HashMap<LocalId, usize>,
    /// How many of those sit on the spine of a statement the walk reads.
    spine_departures: HashMap<LocalId, usize>,
    /// The doors each local leaves by, as the walk will mark them.
    doors_left_by: DoorTally,
    /// The locals the door table lists at the node being closed.
    doors_here: HashSet<LocalId>,
    /// The locals that leave somewhere the door table lists no door: read
    /// through a block, an `&` or a `*` the table does not peel. The walk
    /// sets no flag there, so such a name carries none.
    unlisted: HashSet<LocalId>,
    /// How deep the visit is inside a statement the drop-insertion walk does
    /// not read in place (a deferred one, scheduled onto the exits instead): a
    /// departure there is counted but never on a spine.
    unseen_depth: usize,
    /// How deep the visit is inside an expression whose body runs apart from
    /// the statement holding it (a closure, a launch), where
    /// no mark of this frame can stand before a door.
    opaque_depth: usize,
    calls: CallMoves<'a>,
    /// The doors a drop flag is planned and marked from.
    doors: DepartureDoors<'a>,
    /// Which locals a value that leaves may be, behind a branch or a call.
    results: CalleeReturns<'a>,
    teardown: TeardownFacts<'a>,
    /// The local this allocation is being bound to, when the site is a
    /// declaration's initialiser.
    declaring: Option<LocalId>,
    /// The locals each struct local holds through the literals it is given.
    held_by: HashMap<LocalId, HashSet<LocalId>>,
    /// The block each local is declared in.
    declared_in: HashMap<LocalId, BlockSerial>,
    open_block: BlockSerial,
    /// The serial of the last block opened, whether or not it is still open.
    blocks_opened: BlockSerial,
}

/// A block of the body, numbered as the visit opens it: of two blocks open at
/// once, the inner one has the greater number.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
struct BlockSerial(usize);

impl BlockSerial {
    fn next(self) -> Self {
        Self(self.0 + 1)
    }
}

impl MovedOutCollector<'_> {
    /// Close the visit: the moved set, the part of it only calls on a spine
    /// move, and the names every door of which the walk marks.
    fn finish(mut self) -> MovedLocals {
        self.move_what_moved_structs_hold();
        let rebindable = self
            .moved
            .iter()
            .copied()
            .filter(|local| !self.moved_beyond_calls.contains(local))
            .filter(|local| self.call_departures.get(local) == self.spine_departures.get(local))
            .collect();
        let flaggable = self
            .doors_left_by
            .flaggable()
            .into_iter()
            .filter(|local| !self.unlisted.contains(local))
            .collect();
        MovedLocals {
            flaggable,
            doors: self.doors_left_by.into_counts(),
            all: self.moved,
            rebindable,
        }
    }

    /// Count the doors at `node`, read from the one table the walk marks from.
    ///
    /// A constructor whose object this body never tears down takes nothing
    /// over ([`Self::teardown_will_run`]), so its arguments do not leave; the
    /// table, which reads the node alone, still lists them, and a flag on such
    /// a name would be set at a door nothing walks through. The name is refused
    /// a flag instead.
    fn count_doors(&mut self, node: &HirExpr) {
        let object = match node.allocation_ctor_type() {
            Some(class) if !self.teardown_will_run(class) => ObjectTeardown::Never,
            Some(_) | None => ObjectTeardown::Runs,
        };
        let reach = match (self.unseen_depth, self.opaque_depth) {
            (0, 0) => DoorReach::Marked,
            _ => DoorReach::Unmarked,
        };
        let doors = self.doors.at(node);
        self.doors_here = doors.iter().map(|door| door.local).collect();
        self.doors_left_by.note(doors, object, reach);
    }

    /// Record that `local` leaves at the node being closed, and refuse it a
    /// flag when the door table lists no door for it there.
    fn note_departure(&mut self, local: LocalId) {
        self.moved.insert(local);
        if !self.doors_here.contains(&local) {
            self.unlisted.insert(local);
        }
    }

    /// Record a departure that is not a call argument.
    fn move_beyond_calls(&mut self, local: LocalId) {
        self.note_departure(local);
        self.moved_beyond_calls.insert(local);
    }

    /// `value` leaves for a holder that releases it: every local it may be goes,
    /// and what the struct literals it can be hold goes along.
    ///
    /// `keep.node = c ? a : b` and `keep.node = a.itself()` give the field the
    /// storage of a name as surely as `keep.node = a` does. Which name left is
    /// not known, so each is withheld: the ones that stayed leak, where a release
    /// of the one that left would free what its holder still reads.
    fn move_with(&mut self, value: &HirExpr) {
        self.move_what_literals_hold(value);
        for local in self.results.locals_named_by(value) {
            self.move_beyond_calls(local);
        }
    }

    /// The slots of an array literal take the names the array was proven to release;
    /// any other name stays its own.
    fn move_into_slots(&mut self, values: &[HirExpr]) {
        for value in values {
            for local in self.results.names_given_to_slot(value) {
                if self.doors.array_takes(local) {
                    self.move_beyond_calls(local);
                }
            }
        }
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
    ///
    /// The name is read through the wrappers of the same storage: a `T | null`
    /// local checked against `null` and given as a `T` arrives under a cast.
    fn note_ctor_args(&mut self, alloc: &HirExpr) {
        let Some(class) = alloc.allocation_ctor_type() else {
            return;
        };
        let released_by_the_object = self.teardown_will_run(class);
        let facts = self.calls.facts;
        for arg in facts.allocation_ctor_args(alloc) {
            if arg.value.ty.is_strong_refcounted() || !arg.retains() {
                continue;
            }
            match released_by_the_object {
                true => self.move_with(arg.value),
                false => self.move_what_the_object_outlives(arg.value),
            }
        }
    }

    /// Note the arguments `super(args)` gives to the object being built. It outlives this
    /// body whatever its class, so a name the base constructor keeps is never this
    /// scope's to release.
    fn note_super_args(&mut self, call: &HirSuperCall) {
        // The table lists the doors of an expression, and this one is a statement's.
        self.doors_here.clear();
        let facts = self.calls.facts;
        for arg in facts.constructor_args(call.base_ctor, &call.args) {
            if arg.retains() && !arg.value.ty.is_strong_refcounted() {
                self.move_with(arg.value);
            }
        }
    }

    /// `value` goes into an object nothing tears down, so its names keep their
    /// release, save those whose block closes while the object is still read:
    /// `{ let t = make(); b = new Box(t); }` leaves `b` holding `t`.
    fn move_what_the_object_outlives(&mut self, value: &HirExpr) {
        let holder = self
            .declaring
            .and_then(|local| self.declared_in.get(&local));
        let Some(holder) = holder.copied() else {
            return;
        };
        for local in self.results.locals_named_by(value) {
            if self
                .declared_in
                .get(&local)
                .is_some_and(|block| *block > holder)
            {
                self.move_beyond_calls(local);
            }
        }
    }
}

#[cfg(test)]
mod support {
    use axle_hir::program::{HirFunction, HirProgram};

    use super::*;
    use crate::hir_passes::memory::drop_insertion::test_support::with_program_tables;

    /// `collect_moved_out` over one function, under the tables the pass
    /// computes for `program`.
    pub(super) fn moved_locals_of(program: &HirProgram, f: &HirFunction) -> MovedLocals {
        let rebound_locals = f.body.binding_writes().locals;
        with_program_tables(program, |tables| {
            tables.moved_locals(f, &rebound_locals, tables.departure_doors(None))
        })
    }

    /// The locals the body moves out, whichever way.
    pub(super) fn moved_out_of(program: &HirProgram, f: &HirFunction) -> HashSet<LocalId> {
        moved_locals_of(program, f).all
    }
}

#[cfg(test)]
mod held_by_literals_tests;

#[cfg(test)]
mod narrowed_tests;

#[cfg(test)]
mod ctor_arg_tests {
    use axle_hir::expr::HirExprKind;
    use axle_hir::stmt::{HirStmt, HirStmtKind};
    use axle_hir::visitor::{walk_hir_expr, walk_hir_stmt};

    use super::support::moved_out_of;
    use super::*;
    use crate::tests;

    /// The source of `tests/samples/compile_pass/memory/
    /// array_argument_parked_in_a_constructor_field.axle`, minus its header.
    const PARKED_IN_A_CTOR_FIELD: &str = "class Holder {
    pub(file) data : i64[];
    n : i64;

    Holder(xs : i64[], k : i64) {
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
    var a : i64[] = new i64[4];
    a[0] = 7;
    var h = new Holder(a, 3);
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
        let main = hir
            .functions
            .iter()
            .find(|f| f.name == "main")
            .expect("the guard program declares `main`");
        let mut binding = FirstMallocBinding::default();
        binding.visit_block(&main.body);
        let buf = binding.local.expect("`a` is bound to a `new i64[4]`");
        assert!(
            moved_out_of(&hir, main).contains(&buf),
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

    Holder(xs : i64[], k : i64) {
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
    var a : i64[] = new i64[2];
    var b : i64[] = new i64[2];
    var h = new Holder(a, 1);
    h = new Holder(b, 1);
    return h.data[0] as i32;
}
";
        let hir = tests::analyze_code(src).expect("the guard program must compile");
        let main = hir
            .functions
            .iter()
            .find(|f| f.name == "main")
            .expect("the guard program declares `main`");
        assert!(
            moved_out_of(&hir, main).is_empty(),
            "no teardown runs for a rebound object, so neither buffer is moved"
        );
    }
}

#[cfg(test)]
mod call_site_tests {
    use super::support::{moved_locals_of, moved_out_of};
    use crate::hir_passes::memory::drop_insertion::test_support::flagged_names;
    use crate::tests;

    /// The names of the locals of `function` in `source` that the move collector
    /// gives away, in the function's own local order.
    fn moved_out_names(source: &str, function: &str) -> Vec<String> {
        let program = tests::analyze_code_uninlined(source);
        let f = program
            .functions
            .iter()
            .find(|f| f.name == function)
            .expect("the fixture declares the function");
        let moved = moved_out_of(&program, f);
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
        let f = program
            .functions
            .iter()
            .find(|f| f.name == function)
            .expect("the fixture declares the function");
        let moved = moved_locals_of(&program, f);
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
    var a : i64[] = new i64[4];
    a[0] = 5;
    sink(own a);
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
    var a : i64[] = new i64[4];
    a[0] = 5;
    if (n > 0 && probe(own a) > 0) {{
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

    Keeper() {{}}
}}
fn park(mut s : Keeper) : i64 {{
    var a : i64[] = new i64[4];
    a[0] = 6;
    sink(own a);
    a = new i64[4];
    s.data = a;
    return 0;
}}
"
        );
        assert!(rebindable_names(&source, "park").is_empty());
    }

    /// The names of the locals of `function` in `source` the pass flagged.
    fn flagged_names_in(source: &str, function: &str) -> Vec<String> {
        let program = tests::analyze_code_uninlined(source);
        let f = program
            .functions
            .iter()
            .find(|f| f.name == function)
            .expect("the fixture declares the function");
        flagged_names(f)
    }

    /// A store into a field is a door the walk marks like a call argument:
    /// a name parked in a field under a branch can carry a flag. A door in a
    /// deferred body is one the walk never reads in place, so it cannot.
    #[test]
    fn test_collect_moved_out_a_local_parked_in_a_field_under_a_branch_is_flaggable() {
        let keeper = "class Keeper {
    pub(file) data : i64[] | null;

    Keeper() {}
}
";
        let parked = format!(
            "{keeper}fn park(mut s : Keeper, n : i64) : i64 {{
    var a : i64[] = new i64[4];
    a[0] = 6;
    if (n > 0) {{ s.data = a; }}
    return 0;
}}
"
        );
        assert_eq!(flagged_names_in(&parked, "park"), vec!["a".to_string()]);
        let deferred = format!(
            "{OWN_SINK}fn park(n : i64) : i64 {{
    var a : i64[] = new i64[4];
    a[0] = 6;
    defer {{ sink(own a); }}
    return 0;
}}
"
        );
        assert!(flagged_names_in(&deferred, "park").is_empty());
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
    var a : i64[] = new i64[4];
    a[0] = 5;
    return sink(own a);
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
    var a : i64[] = new i64[4];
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
    var a : i64[] = new i64[4];
    var b : i64[] = new i64[4];
    a[0] = 1;
    b[0] = 2;
    return pick(a, own b);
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
    var a : i64[] = new i64[n];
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

    Keeper() {}
}
fn park(mut s : Keeper) : i64 {
    var a : i64[] = new i64[4];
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
    var a : i64[] = new i64[4];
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

    Peeker(xs : i64[]) {
        self.n = xs[0];
    }
}
fn readPeeker() : i64 {
    var a : i64[] = new i64[4];
    a[0] = 9;
    let r : Peeker = new Peeker(a);
    return r.n;
}
",
            "readPeeker",
        );
        assert!(names.is_empty(), "{names:?}");
    }

    /// `super(…)` runs a constructor: the array the base stores leaves, the one it only
    /// reads does not, and a counted handle is shared rather than given.
    #[test]
    fn test_collect_moved_out_a_super_argument_leaves_when_the_base_keeps_it() {
        let names = moved_out_names(
            "class Tag { pub n : i64; Tag(n : i64) { self.n = n; } }
class Base {
    pub kept : i64[];
    pub held : Shared<Tag>;
    pub n : i64;
    Base(own kept : i64[], read : i64[], held : Shared<Tag>) {
        self.kept = kept;
        self.held = held;
        self.n = read[0];
    }
}
class Derived extends Base {
    Derived(n : i64) {
        let given : i64[] = new i64[n];
        let lent : i64[] = new i64[n];
        let counted : Shared<Tag> = share new Tag(n);
        super(own given, lent, counted);
    }
}
fn main() : i64 { let d = new Derived(3); return d.n; }
",
            "Derived::__ctor",
        );
        assert_eq!(names, ["given"]);
    }
}

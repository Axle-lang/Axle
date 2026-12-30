# Retention across a call

**What.** Whether a value handed to a call is still owned by the caller after the call returns, or is kept by the callee. The facts answer whether the caller may release an argument, and when it may not.

**Why.** A callee that parks an argument past the call (a store into a field, a launched task, or a callee nobody can name) would leave a freed block behind if the caller released it. Where the compiler cannot prove the callee lets go, the answer is retention, so an unproven case costs a leak.

**How.** `axle_sema_facts::ownership` builds a per-parameter store-away table (`store_away::build`), saturated over the forwarding edges between bodies. A call site whose callee cannot be named marks its arguments retained on the spot (`forward::note_forward`).

## The declared convention is not the whole answer

A parameter's declared `OwnershipKind` answers a different question from the
one its callers ask. `own` describes the **right to release**; retention is
about **what happens to the value**, and a callee can keep a borrowed argument
without claiming any right over it:

```axle
class Box { data : i64[]; }
fn keep(bx : Box, xs : i64[]) { bx.data = xs; }   // `xs` outlives the call
```

The HIR is unambiguous — `keep`'s entire body is `param#0.field#0 = param#1` —
so `axle_sema_facts::ownership::param::store_away` derives it, and `retains_arg` reads that
table **before** the convention.

The body is walked **once**. The walk records what each value is read from and
where it goes, and `BodyFlows::settle` resolves the names afterwards:

```text
 ys = xs;         bind  ys   ◄─ xs
 bx.data = ys;    keep  ys                 settle ─►  ys may be xs
 fill(ys);        hand  ys ─► fill, #0                xs is kept; xs flows into fill, #0
```

So a store above the binding it reads (a loop's second turn) is answered like one
below it, and a function that takes no parameter is not walked at all.

A constructor is the same body under another spelling, and the commonest one:

```axle
class Holder { data : i64[]; Holder(xs : i64[]) { self.data = xs; } }
```

A `new Holder(..)` node carries no call target, so it is answered by
`allocation_ctor_args` rather than `retains_arg`. The one question that makes
the difference: the site resolved *which* constructor it runs, and the facts
are read at that `FunctionId` with the implicit `self` receiver skipped — a
class may declare several, and a class-keyed answer is whichever of them the
table recorded last. Both readers consult the body before the convention, or
the two spellings of one program would get opposite verdicts.

## A launch keeps its arguments too

A `spawn` hands its arguments to a task that reads them for its whole run —
longer than the frame that borrowed them. So a parameter this body passes to a
launch is **retained** in the same table, whatever the launched body does with
it. The rule lives in `crates/2-sema/axle_sema_facts/src/ownership/param/store_away/launch.rs`.

Left at "keeps nothing", the caller of this function would release, or
stack-promote and pop, an object the task still reads, and `monitor_exclusion`
would read its allocation as confined and drop the lock the task also takes. The
rung is `Retained`, never `Sole` — the task does not take possession of what
this body only borrowed — and three kinds of argument are not held: a
`Shared<T>` (the launch raises its own count), a stdlib handle (an index the
launch leaves open) and a type with no storage behind it. The price is a leak at
the caller, where the other reading is a use after free under a live task. The
*capture* the `spawn` walk performs on a local is another mechanism: it answers
for the frame's own bindings, and a parameter has none.

The parameter capture walk (`ownership/param/capture/walk.rs`) holds the same
line for an `own` parameter. Every launch argument is captured on the `Spawned`
channel, and the consumer's read-through policy is not asked: that policy proves
a callee that returns, not one that outlives the frame. A captured `own`
parameter is withheld from the frame's release, so the frame never frees what
the task still reads.

Who releases it is the handover stamp (`escape/handover`). An `own` parameter
whose only appearance in the body is the launch, outside a loop, is stamped
`Transferred` and the worker releases it once when the target returns; the frame
withholds it either way, so exactly one side releases. Any other use leaves it
`Lent`: a leak, never a second release.

A parameter the function only borrows is not on this path at all: handing a
borrowed object to a launch is refused (**E0509**, `hir_checks/ownership/launch_borrow.rs`).
The retention above therefore matters for the arguments that stay legal and still
name storage the caller keeps: an `own` parameter and a `string`.

## The fact does not stop at the function boundary

A body can retain a parameter without storing anything itself, by handing it to
someone who does:

```axle
fn make(xs : i64[]) : Holder { return new Holder(xs, 3); }
```

`make` writes to no field, so reading its body alone answers "retains nothing"
— and that reading is correct about `make` and wrong about the program. The
caller then releases the buffer at scope exit while `Holder`'s teardown
releases the same block.

So the table is built in two stages. Each body settles what it can alone, and
records the argument positions it forwards a parameter into; those forwardings
are the edges of a graph over `(function, parameter)` pairs — flattened to bare
node numbers by `axle_sema_facts::call::param_index::ParamIndex`, so the kernel driver never
learns what a node stands for (R-09) — and the fact is saturated along them by
the kernel's `propagate`. A parameter inherits the retention of every position
it reaches; the edge runs from the callee's parameter to the caller's, because
inheritance flows that way.

## A value put inside another one

A struct, a tuple or an enum is no owner of its own: it carries what it was given to wherever it is stored. So a store asks about each value the stored one is made of (`HirExpr::values_put_in_place`), at any depth and through every choice.

```text
 self.kept = Outer { inner: Line { src: s, size: n } }
             │              │           │        └─ a number: copied, nothing kept
             │              │           └────────── s : string  → Retained
             └── opened ────┘
```

| The body writes | `s` is |
|---|---|
| `self.kept = Line { src: s };` | kept |
| `let l = Line { src: s }; self.kept = l;` | kept: the name `l` carries `s` |
| `let l = Line { src: s }; self.text = l.src;` | kept: read back out, it is still `s` |
| `match (w) { Word::Text(x) => { self.text = x; }, … }` | kept when `w` carries `s`: a binder reads out of the scrutinee |
| `l.src = s;`, `l` declared `mut l : Line` | kept: a `mut` struct is the caller's own place |
| `l.src = s;`, `l` a local | kept only if `l` goes further |
| `let l = Line { src: s }; self.size = l.size;` | not kept: only a number leaves the frame |

Each value gets the rung of **its own** type, exactly as if it had been stored bare: an array in a struct is `Sole`, a text is `Retained`.

`super(…)` is a hand-over like any other. Its arguments go to the base constructor, so what the base keeps reaches the derived constructor, at every level.

```text
 Low(s) ── super(s) ──► Mid(s) ── super(s) ──► Base(s) { self.kept = s; }
   ▲                      ▲                      │
   └───── Retained ───────┴────── Retained ──────┘
```

Guards: `param/store_away/held_inside_tests.rs`, and the sample `tests/samples/compile_pass/memory/a_value_put_inside_a_struct_is_released_once.axle`.

## Not kept is not the same as released

The table answers its first reader, the caller that wants to release a borrowed
argument. The flow check asks the opposite question of an `own` parameter: **did
the object die in the call?** A value the scan does not follow is safe for the
first and wrong for the second, so it has a rung of its own.

| Rung | The body… | `retains()` | Proven dead |
|---|---|---|---|
| `Nothing` | only reads the parameter | no | yes |
| `Unfollowed` | puts it in a value that stays in the frame or in a closure, throws it, or returns it | no | no |
| `Retained` | keeps it past the call | yes | no |
| `Sole` | keeps it as the only owner | yes | no |

`param/store_away/unfollowed.rs` finds the second rung by listing the positions
that only read a value or that the scan already records, and raising every
parameter met elsewhere. It runs on the bodies that take an `own` parameter. The
rung travels along the forwarding edges like the others, and crosses to an importing
program as `BodyKeep::Unfollowed`.

## A body compiled elsewhere

A stdlib method with an Axle body is compiled once, by the stdlib build, and
reaches a program as a declaration: no body to scan, and every parameter
rebuilt as borrowed. Its row would read "keeps nothing" for a constructor that
does `self.data = data`:

```axle
let data : i8[] = new i8[2];
let bs = new ByteArrayInputStream(data, 2);   // stores `data` in a field
```

The caller then kept `data` on its own release list while the stream's teardown
released it too. So the verdict travels with the declaration:

1. The build that has the body derives the row
   (`OwnershipFacts::exported_keeps`, declaration and body joined, since the
   consumer does not get the `own` either) and writes it to
   `HirFunctionExport::kept_params`, or to `HirClassExport::ctor_kept_params`
   for a constructor, which is not a function export.
2. The stdlib synthesis restates each entry on the parameter it builds
   (`HirParameter::set_body_keep`, a `BodyKeep`).
3. `store_away` starts every row from that stamp (`Scan::keeps_of`), so a
   body-less function answers what its own build derived and a caller that
   forwards to it inherits the rung through the ordinary edge.

Which way the default runs: an entry nobody wrote is `Nothing`, the
double-free direction. That is what a foreign function with no Axle body has
always read as; a writer that has the body must fill the row. The guard is
`compile_pass/memory/stdlib_constructor_keeps_the_buffer_it_wraps.axle`.

## A callee it cannot name is not a callee it can clear

The saturation reaches a callee's verdict only when it can say which body runs.
A call through a function value, a cross-module import and a resolution that
missed all fail that, and recording no forwarding edge for them is not neutral —
it leaves the row at `false`, which *is* the claim "the callee does not keep
this", made about a body nothing read. So a site whose callee has no name marks
its arguments retained where they stand.

A trait slot is the case that looks unnameable and is not:

```axle
trait Sink { fn take(mut self, xs : i64[]); }
fn mid(s : Sink, xs : i64[]) { s.take(xs); }      // which `take`?
```

Which `take` runs is a run-time choice, but the set it is chosen from is closed:
the call lowers to a `switch` over the trait's dispatch rows, whose default arm
aborts. `axle_sema_facts::call::trait_rows::TraitRows` holds those rows (the
classes that declare the trait, plus the coercion boxes of header-less declarers), and
the scan files one forwarding edge **per declarer**, for every argument, the
receiver included. The parameter then inherits the join of what each body does:
kept if one declarer parks it, lent if all only read. `retains_arg` and
`keep_of` answer a `TraitMethod` target the same way, over the same rows.

**One question, three axes.** Who may hold an argument once the call returns is
asked in one place, `OwnershipFacts::holders_of` (`retention/kept.rs`), and
answered as an `ArgumentHolders`: the callee (an `own` or parked parameter, an
unresolved target, a builtin row that keeps), the coroutine frame of a machine
callee, and the owned container of a move-in slot. For a trait slot the three are
**joined over every body together**, so one machine or container-moving
declarer is seen whichever axis the reader asks. `retains_arg`,
`retains_arg_or_frames_it`, `moves_into_container`, `lends_arg` and `lends_address` are
projections of it; no reader derives a narrower answer of its own.

A method target resolves through the type's method slots
(`HirTypeDef::method_slots`), the table `HirProgram::resolve_call_fid` reads, so a
struct or enum method names its body here as a class method does. A type left out
of that table would answer every argument of its method calls as kept by an
unresolved callee: no release after the call, and a struct method called on a
constructor's field would keep the object off the stack.

**What a loan asks of the call's value.** `lends_arg` has two proofs for "the value
cannot be a view of the argument". The type: a primitive or `void`. And the callee's
result alias (`OwnershipFacts::result_alias`, the verdict the release side reads): a
`string` result of a callee that is a body, whose alias is `NoInput`, is a copy that
names no argument. That is what lets a scratch `new i8[n]` handed to `bytesToString`
(a native the stdlib contract makes fresh) stay in its frame instead of going to the
heap. The alias half stops at `string` and at a callee that is a body: a builtin,
a constructor and an extern answer `NoInput` for what they compute, and an object or
array result can embed the argument in a way only the callee's retention states.

| Result of the call | Lent when nobody holds the argument |
|---|---|
| primitive, `void`, a lane builtin's value | yes |
| `string` of a body with alias `NoInput` | yes |
| `string` with alias `Input`, `AnyInput` or `Unread` (a getter returning a field, a native the stdlib flags as returning a field) | no: the string may be a view of the argument |
| object, array, struct | no |

Which way it errs: a wrong `true` places the buffer in a frame or an arena reclaimed
while the returned string still points into it, a use-after-free; a wrong `false`
costs an allocator round trip.

**A loan is refused on an open slot.** `lends_arg` (the callee holds nothing and
the call's value cannot name the argument) is what a frame-confined buffer and a
loop's arena scope trust, and both stamps are persisted with the node. A stdlib
build compiles the library without the classes a user will write, so its trait
slots are an **open** declarer set (`ImplementerSet::Open`): a later class can
keep the buffer behind a call whose placement was decided without it, and the
frame slot or arena would be gone when it reads. A slot of such a build lends
nothing; a named callee, read whole, still does. The other projections keep
joining the rows they can see, because their answer costs a heap tier or a
leak, never a persisted placement.

The receiver gets no exemption. A method may store its `self` in a longer-lived
object (`reg.last = self;`), so a receiver read as "a borrow no declarer can
keep" is stack-promoted in its caller and named by the registry after the frame
is gone (`compile_pass/memory/trait_receiver_parked_by_a_declarer_outlives_the_frame.axle`).
The other direction is as real: read as "kept by an unknown callee", an object
lent to a trait-typed parameter is withheld from its owner's release and nobody
frees it (`compile_pass/memory/trait_param_borrow_leaves_the_object_with_its_caller.axle`).

A trait nobody declares, or a row that lacks the slot, is not a proof over
zero bodies: `TraitRows::bodies` answers `None` and the site falls back to
"retained". The cost is a value the caller keeps alive that it did not have to; the
alternative is `main` releasing the buffer `Box.data` owns, and the
teardown releasing it again. A compiler intrinsic is the one edge dropped
without widening, and for a reason rather than by omission: it is lowered
inline and enters no Axle body at all.

Constructors need no special case: a constructor is a function, and an
allocation node resolves to its `FunctionId` like a call resolves to its
target — the only difference is the implicit `self` receiver, which shifts the
argument index by one. Both the resolution and that shift come from
`axle_sema_facts::call` (`resolve_target` / `resolve_alloc` /
`ALLOC_SELF_OFFSET`), the one copy the interprocedural passes share: reading the
shift as zero attributes the store to `self`, and the parameter that was
actually parked comes back unretained — the double-free direction.

A cycle in the call graph (recursion) settles rather than spins: `propagate`
enqueues each node once. What the saturation cannot follow is a target it
cannot resolve — a trait slot whose declarer set is not known whole, a
builtin, a lambda. A
parameter forwarded only through one of those keeps whatever its own body
settled, which loses a retention rather than inventing one; it is the same gap
`retains_arg` has always had at those sites.

That gap is the one place in the compiler where an unresolved call site has no
safe answer, which is why the shared resolution reports a miss rather than
picking a direction for everyone: the four analyses reading the same graph each
have a conservative side to fall on, and this one does not. The resolution
must also cover every receiver kind: `resolve_target` goes through
`HirProgram::resolve_method`, which indexes inherent methods on a `struct` or an
`enum` as well as on a class, so a parameter such a method parks away is
marked.

The order matters because the two failures are not symmetric, and the doctrine
demands that a defaulting rule name both. Answering *retained* when it is not
costs a leak, plus an allocation the escape pass could have promoted.
Answering *not retained* when it is costs a **double free**: the caller's
teardown releases a block the callee's object still points at, and the crash
lands in the caller on a line that did nothing wrong. So an unrecognised store
shape widens the retained set rather than narrowing it — the scan matches its
target by what it is *not* (a plain local or parameter slot) instead of
enumerating the escaping shapes.

Guard: `tests/samples/compile_pass/memory/array_argument_parked_in_a_field.axle`,
which carries an `// EXPECTED_EXIT: 0` header so the harness *runs* it. The
failure mode is a non-zero exit, not a wrong value, so a compile-only sample
would have certified the bug.

## Limits / Uncabled

| Item | State | Where it would plug in |
|---|---|---|
| Calls to an unnameable callee (vtable, function value, cross-module import, unresolved method) | Arguments are marked retained. This is conservative and costs a leak. | Resolution of the callee in `axle_sema_facts::call`. |
| A buffer passed to a borrowing callee | Not frame-confined: any appearance beyond an index or `.length` names the local. | A per-callee retention proof in `frame_confinement`, reading `OwnershipFacts` as `collect_escaped_block` does. |

## See also

- [`escape-analysis.md`](escape-analysis.md): the escape pass that reads these facts to decide promotion.
- [`fresh-call-results.md`](fresh-call-results.md): what a call's result owns, the other half of a call's effect on the caller.
- [`../tiers/parameter-buffer-release.md`](../tiers/parameter-buffer-release.md): who releases a buffer a parameter names.

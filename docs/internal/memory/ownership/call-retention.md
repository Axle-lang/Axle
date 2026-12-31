# Retention across a call

**What.** Whether a value handed to a call is still owned by the caller after the call returns, or is kept by the callee. The facts answer whether the caller may release an argument, and when it may not.

**Why.** A callee that parks an argument past the call (a store into a field, a launched task, or a callee nobody can name) would leave a freed block behind if the caller released it. Where the compiler cannot prove the callee lets go, the answer is retention, so an unproven case costs a leak.

**How to read it.** `axle_sema_facts::ownership` builds a per-parameter store-away table (`store_away::build`), saturated over the forwarding edges between bodies. A call site whose callee cannot be named marks its arguments retained on the spot (`forward::note_forward`).

```text
 each body, walked once          forwarding edges              the answer
 ┌──────────────────────┐        (param given to a callee)     ┌─────────────────────┐
 │ store_away: what the ├──────► propagate() saturates   ────► │ Keep per parameter  │
 │ body keeps itself    │        the edges callee ──► caller  │ read by retains_arg │
 └──────────────────────┘                                      └─────────────────────┘
```

| Question | Where |
|---|---|
| Is argument `i` kept? Who holds it? | `OwnershipFacts::holders_of`, `retains_arg` (`retention/kept.rs`) |
| Is it only lent (may sit in a frame or arena)? | `lends_arg`, `lends_address` (`retention/kept.rs`) |
| What the body does itself | `ownership/param/store_away.rs` |
| What it inherits from the callees it hands the argument to | `ownership/param/store_away/inheritance.rs` |
| What a launch keeps | `ownership/param/store_away/launch.rs` |

Paths are under `crates/2-sema/axle_sema_facts/src/ownership/`.

## The declared convention is not the whole answer

**`own` (the declared `OwnershipKind`) describes the right to release; retention describes what happens to the value.** A callee can keep a borrowed argument without claiming any right over it:

```axle
class Box { data : i64[]; }
fn keep(bx : Box, xs : i64[]) { bx.data = xs; }   // `xs` outlives the call
```

`keep`'s whole body is `param#0.field#0 = param#1`, so `store_away` derives it, and `retains_arg` reads that table **before** the declared convention.

The body is walked **once**. The walk records what each value is read from and where it goes, and `BodyFlows::settle` resolves the names afterwards:

```text
 ys = xs;         bind  ys   ◄─ xs
 bx.data = ys;    keep  ys                 settle ─►  ys may be xs
 fill(ys);        hand  ys ─► fill, #0                xs is kept; xs flows into fill, #0
```

So a store above the binding it reads (a loop's second turn) is answered like one below it. A function with no parameter is not walked.

### A function value is kept without being owned

The rung a store gives comes from what the value **owns** (`Keep::of_stored_type`), and a
function type shows nothing it owns. It still names the environment of the closure it may be, so
a callee that parks one keeps it (`Keep::of_parked_value`):

| The callee | Rung | The maker of the closure |
|---|---|---|
| calls it, or lends it to a callee that calls it | `Nothing` | keeps the environment in its frame, or releases it |
| stores it, bare or in a tuple or a struct | `Retained` | leaves the environment alone |
| returns it | `Nothing`, and the result names it (`lends_arg` answers no) | leaves the environment alone |

### An element of a joined array is a store

`[last]` writes `last` in a slot of a buffer, which the walk reads as any store.
`[...names, last]` is one node with no store in it, and asks the same thing: the new
array holds `last`, so the callee keeps it. `names` is only read, and stays with its
owner.

| Body | `names` | `last` |
|---|---|---|
| `return [last];` | | kept |
| `return [...names, last];` | not kept | kept |
| `return [...rows, last.length];` | not kept | not kept: a number names no storage |

### A constructor is the same case

The commonest store-away is a constructor:

```axle
class Holder { data : i64[]; Holder(xs : i64[]) { self.data = xs; } }
```

A `new Holder(..)` node carries no call target, so it is answered by `allocation_ctor_args` rather than `retains_arg`.

- The facts are read at the `FunctionId` of **the constructor the site resolved**, with the implicit `self` skipped. A class may declare several, and a class-keyed answer would be whichever the table recorded last.
- `super(..)` runs a constructor too, from a statement. `constructor_args` answers for
  both: `allocation_ctor_args` is that question asked with the constructor of an
  allocation, and a `HirSuperCall` asks it with its `base_ctor`.
- Both readers consult the body before the convention, or the two spellings of one program would get opposite verdicts.

## A launch keeps its arguments too

A `spawn` hands its arguments to a task that reads them for its whole run, longer than the frame that borrowed them. **So a parameter this body passes to a launch is retained**, whatever the launched body does with it (`store_away/launch.rs`).

Left at "keeps nothing", the caller would release, or stack-promote and pop, an object the task still reads. `monitor_exclusion` would also read its allocation as confined and drop a lock the task takes.

| Point | Rule |
|---|---|
| Rung | `Retained`, never `Sole`: the task does not possess what this body only borrowed |
| Not held | a `Shared<T>` (the launch raises its own count), a stdlib handle, a type with no storage |
| Price | a leak at the caller, against a use after free under a live task |

The capture the `spawn` walk performs on a local is another mechanism: it answers for the frame's own bindings, and a parameter has none.

### Who releases a launched `own` parameter

The parameter capture walk (`ownership/param/capture/walk.rs`) holds the same line. Every launch argument is captured on the `Spawned` channel, and the consumer's read-through policy is not asked: that policy proves a callee that returns, not one that outlives the frame. A captured `own` parameter is withheld from the frame's release.

The handover stamp (`escape/handover`) decides who releases it:

| The parameter's appearances | Stamp | Released by |
|---|---|---|
| only the launch, outside a loop | `Transferred` | the worker, once, when the target returns |
| any other use | `Lent` | nobody: a leak, never a second release |

A parameter the function only borrows is not on this path: handing a borrowed object to a launch is refused (**E0509**, `hir_checks/ownership/launch_borrow.rs`). The retention above therefore matters for the legal arguments that still name storage the caller keeps: an `own` parameter and a `string`.

## The fact does not stop at the function boundary

A body can retain a parameter without storing anything itself, by handing it to
someone who does:

```axle
fn make(xs : i64[]) : Holder { return new Holder(xs, 3); }
```

`make` writes no field, so its body alone answers "retains nothing": true about `make`, wrong about the program. The caller would release the buffer while `Holder`'s teardown releases the same block.

So the table is built in two stages:

1. Each body settles what it can alone and records the argument positions it forwards a parameter into.
2. Those forwardings are the edges of a graph over `(function, parameter)` pairs, and the kernel's `propagate` saturates the fact along them.

The pairs are flattened to bare node numbers by `axle_sema_facts::call::param_index::ParamIndex`, so the kernel driver never learns what a node stands for (R-09). A parameter inherits the retention of every position it reaches, so the edge runs from the callee's parameter to the caller's.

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

The table has two readers with opposite needs:

- a caller that wants to release a borrowed argument asks "is it kept?";
- the flow check asks of an `own` parameter: **did the object die in the call?**

A value the scan does not follow is safe for the first and wrong for the second, so it has a rung of its own.

| Rung | The body… | `retains()` | Proven dead |
|---|---|---|---|
| `Nothing` | only reads the parameter | no | yes |
| `Unfollowed` | puts it in a value that stays in the frame or in a closure, throws it, or returns it | no | no |
| `Retained` | keeps it past the call | yes | no |
| `Sole` | keeps it as the only owner | yes | no |

`param/store_away/unfollowed.rs` finds `Unfollowed` by listing the positions that only read a value or that the scan already records, and raising every parameter met elsewhere. It runs on bodies that take an `own` parameter.

The rung travels along the forwarding edges like the others, and crosses to an importing program as `BodyKeep::Unfollowed`.

## The answer is read once

A dozen passes ask what a callee keeps, and each takes its own `OwnershipFacts`. Reading every body is most of the price of one, so the bodies are read by the first pass that asks and the answer is stated on the parameters.

```text
 bodies ──► store_away ──► param_keeps ──► HirParameter::body_keep
                                                  │
        ┌───────────────┬─────────────────┬───────┴─────────┐
        ▼               ▼                 ▼                 ▼
  object_sharing   ownership checks   escape_analyse   drop_insertion …
```

| A function whose parameters are | `store_away` |
|---|---|
| all stated | believes them, and leaves the body alone |
| not all stated: a pass added the function, or gave it other parameters | reads the body, and its callees' statements |

**When the answer changes.** One pass changes what a function keeps: `string_acquire` stores a copy of a text where the body stored the text. What the bodies keep of their **texts** is read again right after it (`param_keeps_after_acquire`); every other parameter keeps its first answer.

```text
 Mine(m : string) { self.message = m; }              m is Retained: the caller must not free it
 Mine(m : string) { self.message = clone(m); }       m is Nothing: the caller frees it
```

Any other rewrite leaves what the function does for its callers as it is. A later reading can still say less (the argument moved into a coroutine frame) or word it otherwise (`Unfollowed` once a release is written beside the use). It never says "kept" where the statement says "not kept", which is the reading that would free an object twice.

`param_keeps` stands after `site_constructor`, `synth_destructors` and `bound_dispatch`: from there on, every call names the body it runs.

Guards: `param_keeps_agreement.rs` withdraws every stamp at the end of sema and reads the bodies of the whole corpus again; `param_keeps_tests.rs` holds the shapes.

## A body compiled elsewhere

A stdlib method with an Axle body is compiled once, by the stdlib build. It reaches a program as a declaration with no body to scan and every parameter rebuilt as borrowed, so a constructor doing `self.data = data` would read "keeps nothing":

```axle
let data : i8[] = new i8[2];
let bs = new ByteArrayInputStream(data, 2);   // stores `data` in a field
```

The caller would keep `data` on its release list while the stream's teardown releases it too. So the verdict travels with the declaration:

1. The build that has the body derives the row
   (`OwnershipFacts::exported_keeps`, declaration and body joined, since the
   consumer does not get the `own` either) and writes it to
   `HirFunctionExport::kept_params`, or to `HirClassExport::ctor_kept_params`
   for a constructor, which is not a function export.
2. The stdlib synthesis restates each entry on the parameter it builds
   (`HirParameter::set_body_keep`, a `BodyKeep`).
3. `store_away` reads that stamp in place of a body (`Keep::stated_by`), so a
   body-less function answers what its own build derived and a caller that
   forwards to it inherits the rung through the ordinary edge.

**The default runs the dangerous way**: an entry nobody wrote is `Nothing`, the double-free direction. A foreign function with no Axle body reads that way, and a writer that has the body must fill the row.

Guard: `tests/samples/compile_pass/memory/stdlib_constructor_keeps_the_buffer_it_wraps.axle`.

## A callee it cannot name is not a callee it can clear

The saturation reaches a callee's verdict only when it knows which body runs. A call through a function value, a cross-module import and a missed resolution do not.

Recording no edge for them would leave the row at `false`, which *is* the claim "the callee does not keep this", about a body nothing read. **So a site whose callee has no name marks its arguments retained where they stand.**

### A trait slot is nameable

It looks unnameable and is not:

```axle
trait Sink { fn take(mut self, xs : i64[]); }
fn mid(s : Sink, xs : i64[]) { s.take(xs); }      // which `take`?
```

Which `take` runs is a run-time choice from a **closed** set: the call lowers to a `switch` over the trait's dispatch rows, whose default arm aborts.

- `axle_sema_facts::call::trait_rows::TraitRows` holds those rows (the classes that declare the trait, plus the coercion boxes of header-less declarers).
- The scan files one forwarding edge **per declarer**, for every argument, the receiver included.
- The parameter inherits the join: kept if one declarer parks it, lent if all only read.
- `retains_arg` and `keep_of` answer a `TraitMethod` target the same way, over the same rows.

### One question, three axes: who holds an argument after the call

It is asked in one place, `OwnershipFacts::holders_of` (`retention/kept.rs`), and answered as an `ArgumentHolders`:

| Holder | Meaning |
|---|---|
| callee | an `own` or parked parameter, an unresolved target, a builtin row that keeps |
| coroutine frame | a machine callee moves every argument into its frame |
| container | a move-in slot of an owned container |

For a trait slot the three are **joined over every body together**, so one machine or container-moving declarer is seen whichever axis the reader asks. `retains_arg`, `retains_arg_or_frames_it`, `moves_into_container`, `lends_arg` and `lends_address` are projections of it; no reader derives a narrower answer.

A method target resolves through the type's method slots (`HirTypeDef::method_slots`), the table `HirProgram::resolve_call_fid` reads, so a struct or enum method names its body as a class method does. A type left out of that table would answer every argument of its method calls as kept: no release after the call, and an object stays off the stack.

## When an argument is only lent

`lends_arg` answers for a placement bounded by a frame or a loop iteration. It needs **nobody holding the argument**, a callee known whole, and a call value that **cannot be a view** of the argument. Two proofs give the last:

- **The type** names no storage: a number, `void`, a struct of plain data, or a lane builtin's value.
- **The callee's result alias** (`OwnershipFacts::result_alias`): a `string` result of a body whose alias is `NoInput` is a copy. This is what lets a scratch `new i8[n]` handed to `bytesToString` stay in its frame.

The alias half stops at `string` and at a callee that is a body: a builtin, a constructor and an extern answer `NoInput` for what they compute, and an object or array result can embed the argument in a way only the callee's retention states.

| Result of the call | Lent when nobody holds the argument |
|---|---|
| number, `void`, plain-data struct, a lane builtin's value | yes |
| `string` of a body with alias `NoInput` | yes |
| `string` with alias `Input`, `AnyInput` or `Unread` (a getter returning a field, a native the stdlib flags as returning a field) | no: the string may be a view of the argument |
| object, array, struct holding storage | no |

A wrong `true` places the buffer in a frame or arena reclaimed while the returned string points into it (use after free); a wrong `false` costs an allocator round trip.

`lends_address` asks less of the value: can the object's **address** come back through the call? A `string` a getter returns may be storage the argument owns, but it is never the argument's address. Constructors ask this of a call they hand their receiver to.

### A loan is refused on an open trait slot

A frame-confined buffer and a loop's arena scope trust `lends_arg`, and both stamps are persisted with the node. A stdlib build compiles the library without the classes a user will write, so its trait slots are an **open** declarer set (`ImplementerSet::Open`): a later class could keep the buffer behind a call placed without it.

So a slot of such a build lends nothing, while a named callee still does. The other projections keep joining the rows they can see, because their error costs a heap tier or a leak, never a persisted placement.

### The receiver gets no exemption

A method may store `self` in a longer-lived object (`reg.last = self;`). Both directions bite:

| Receiver read as | Result | Guard |
|---|---|---|
| "a borrow no declarer can keep" | stack-promoted, then named after the frame is gone | `tests/samples/compile_pass/memory/trait_receiver_parked_by_a_declarer_outlives_the_frame.axle` |
| "kept by an unknown callee" | withheld from its owner's release: nobody frees it | `tests/samples/compile_pass/memory/trait_param_borrow_leaves_the_object_with_its_caller.axle` |

## Which way a doubt goes

| Wrong answer | Cost |
|---|---|
| *retained* when it is not | a leak, plus an allocation escape promotion could have placed |
| *not retained* when it is | a **double free**: the caller's teardown releases a block the callee's object still points at |

So an unrecognised store shape widens the retained set: the scan matches its target by what it is **not** (a plain local or parameter slot) instead of enumerating the escaping shapes.

- A trait nobody declares, or a row that lacks the slot, is not a proof over zero bodies: `TraitRows::bodies` answers `None` and the site falls back to "retained".
- A compiler intrinsic is the one edge dropped without widening: it is lowered inline and enters no Axle body.
- A cycle (recursion) settles: `propagate` enqueues each node once.
- A target the saturation cannot resolve (a trait slot whose declarer set is not known whole, a builtin, a lambda) adds no edge. A parameter forwarded only through one keeps what its own body settled, which loses a retention rather than inventing one.

That last gap is the one place where an unresolved call site has no safe default, which is why the shared resolution reports a miss instead of picking a direction for every analysis.

### Resolution covers every receiver, and constructors

- `resolve_target` goes through `HirProgram::resolve_method`, which indexes inherent methods of a `struct` or an `enum` as well as a class.
- A constructor is a function: an allocation node resolves to its `FunctionId`, and a `super(…)` to the base constructor it names. The implicit `self` shifts the argument index by one.
- Resolution and shift come from `axle_sema_facts::call` (`resolve_target`, `resolve_alloc`, `ALLOC_SELF_OFFSET`), one copy shared by the interprocedural passes. Reading the shift as zero attributes the store to `self` and leaves the parked parameter unretained.

Guard: `tests/samples/compile_pass/memory/array_argument_parked_in_a_field.axle`. It carries `// EXPECTED_EXIT: 0`, so the harness **runs** it: the failure is a non-zero exit, not a wrong value.

## Limits / Uncabled

| Item | State | Where it would plug in |
|---|---|---|
| Calls to an unnameable callee (vtable, function value, cross-module import, unresolved method) | Arguments are marked retained. This is conservative and costs a leak. | Resolution of the callee in `axle_sema_facts::call`. |
| A buffer passed to a callee on an open trait slot of a stdlib build | Not frame-confined | the declarer set of the slot |

## See also

- [`escape-analysis.md`](escape-analysis.md): the escape pass that reads these facts to decide promotion.
- [`fresh-call-results.md`](fresh-call-results.md): what a call's result owns, the other half of a call's effect on the caller.
- [`../tiers/parameter-buffer-release.md`](../tiers/parameter-buffer-release.md): who releases a buffer a parameter names.

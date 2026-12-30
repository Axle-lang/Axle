# Class invariants

**What.** The **class invariants** tier: relations between a class's own fields
that every method re-establishes.

**Why.** A hash table's `self.keys[h & self.mask]` rests on facts spanning the
constructor, the grow method and the accessor.

**How to read it.** The three steps, the engine, what a refused method costs,
the privacy contract, then the soundness rules.

| Field | Written by | Proves | Read by | If the proof fails |
|---|---|---|---|---|
| `HirProgram::class_invariants` | `invariant/class_invariant.rs` (`set_class_invariants`) | each edge `hi − lo ≤ bound` holds at every method entry and exit | no production pass: `invariant/consume.rs` takes the returned edges; tests read the field | the edge is dropped, so the dependent guard stays |

| Question | Section |
|---|---|
| Why was my invariant dropped? | [a reset the solver cannot follow](#a-reset-the-solver-cannot-follow), [soundness](#soundness-discipline) |
| Why does a `pub` or external store matter? | [field-write privacy](#the-enabling-contract--field-write-privacy-e0004) |
| Why is a counter not proven `>= 0`? | [soundness](#soundness-discipline) |

It runs inside the `relational` row of the analyses table.

## What, why, how

A container such as a hash table indexes `self.keys[slot]` with
`slot = h & self.mask`. That access is safe only if `mask == cap - 1`,
`keys.length == cap`, and `cap >= 1` hold **at every point of the class's
life**, not just at one point of one method. No local analysis of one method
can establish a fact that spans the constructor, the grow method and the
accessor. This tier proves such **class invariants**: relations between the
class's own fields that every method re-establishes.

It works in three steps:

1. **Infer** a candidate set of relations from the constructor's exit state.
2. **Verify** each candidate by assume-guarantee: assume the set at every
   method's entry, and keep a candidate only if every method re-establishes it
   at every exit.
3. **Consume** the verified set in each method's elision dataflow.

```text
  ctor exit:  mask == cap − 1 , keys.length == cap , cap >= 1      (candidates)
                       │
  for each method m:   assume(candidates) at entry
                       run m's dataflow
                       does m re-establish each candidate at every exit?
                       ├── yes ─▶ keep
                       └── no  ─▶ drop that candidate, re-verify the rest
                       │
  verified set ──▶ re-injected after every call that may rebind a field
                       │
  every method:  keys[h & mask]  ⇒  0 ≤ slot ≤ mask < cap = keys.length ⇒ no check
```

A candidate is kept only if it survives the whole set. Dropping one can break
another that depended on it, so the set is refined until it is stable. That is
the greatest fixpoint.

Two tiers are built on this one. [`positivity.md`](positivity.md) proves the `cap >= 1` floor the write path needs, and [`arraylist-size-cap.md`](arraylist-size-cap.md) closes `len <= cap` for a growing container.

## Class invariants — `invariant/`

The invariant engine runs per class (`class_invariants`). Its verified edges are
published on `HirProgram::class_invariants`, through
`invariant/class_invariant.rs`. The inference and verification themselves stamp
no HIR fields.

The descent itself is the kernel's (`refine_greatest_fixpoint_batch`), and so is
the dataflow each method is solved with. The folder holds the policy:

| File | Decides |
|---|---|
| `invariant.rs` | which classes are derived, in id order |
| `class_derivation.rs` | the stages one class goes through, and the gates that withdraw an edge by field |
| `verify.rs` | which methods a round asks, what each assumes, what a refusal withdraws |
| `template_instances.rs` | which instance of a generic class derives for its siblings |
| `invariant_solve.rs` | one body solved and its exits read |
| `consume.rs` | seeding the verified edges into a consumer, and the state-gated closures |
| `edge_fields.rs`, `field_mutation.rs`, `external_write.rs` | which fields an edge names, and which writers rebind or escape them |
| `literal_writes.rs`, `static_lengths.rs` | edges kept without modelling the writer, and the length a `T[N]` field has by type |
| `place_inv.rs` | a `self`-rooted edge restated on a parameter or a local instance |

**One instance derives for its template.** The instances of a generic class
share its field layout and an invariant names only field indices. The first
instance with a constructor to read claims the template (the kernel's
`ClaimTable`), runs the fixpoint, and every other instance is handed its answer.

**Inference** runs the field-term dataflow over the constructor and reads the
field-to-field relations proven at its exit. This is the candidate set
(`field_edges` in `invariant/invariant_solve.rs`). The query is transitive, so
`mask == cap - 1` is captured even though the constructor argument `n` it comes
from is not a field.

**The constructor is solved once.** A constructor assumes nothing at entry, so
no round of the verification changes what its exits prove. `ConstructorSolves`
(`invariant/invariant_solve.rs`) runs its dataflow on the first ask, and the
inference and every round read that one `SolvedBody`.

Guard: `crates/2-sema/axle_sema_passes/src/hir_analyses/bounds/relational/constructor_solves_tests.rs`, the
reused solve against a solve of its own, edge by edge.

**Verification** is an assume-guarantee fixpoint. A candidate is kept only if
**every** method re-establishes it at **every** exit, assuming the current set
at entry and re-injecting it after each `mut self` barrier. A sibling call that
may rebind a field is treated inductively, as a call that preserves the set.

- A method that never **rebinds** a field the invariant names is skipped
  wholesale. This lets a container verify despite a `get` or probe loop the CFG
  cannot model.
- An unmodellable rebinding method drops the edges that name a field it rebinds,
  **unless** every write into that field is an integer literal the edge already
  admits (`invariant/literal_writes.rs`). For example, `self.count = 0` inside a
  method the CFG refuses still keeps a ceiling on `count`. Wherever the store
  sits, the field holds either its entry value or that constant. This is sound by
  omission.

> **Load-bearing detail:** `rebound_fields` must walk `body.result`, not only
> `body.stmts`. Sema parks a block's last statement (for example
> `self.len = self.len + 1`) in the tail. Missing it leaves a rebinding method
> unverified, so a constructor-only relation (`len == 0`) survives as a false
> invariant `len <= 0`. Guarded by
> `test_tail_statement_rebind_is_verified_so_no_false_nonpositive_invariant`.

### A reset the solver cannot follow

When the CFG builder refuses a method, the edges naming a field it rebinds
survive only if the body proves them without being modelled. The refusal
reasons are a `try`, a `synchronized`, a `super` call, or a nested item. A
`defer` is taken over by `drop_insertion`, and is gone before this phase. The
`if`, `while`, `do`, `for` and `for-of` forms are all modelled.

The proof has two conditions:

- every write to that field is a store of an integer **literal** the edge admits;
- the body holds no field barrier (`graph::field_barrier::body_has_field_barrier`):
  no call receiving `self`, no lambda, no address taken.

| Edge shape | Literal condition |
|---|---|
| ceiling `f − Zero ≤ c` | literal `≤ c` |
| floor `Zero − f ≤ c` | literal `≥ −c` |
| counter against a length `f − FieldLen(g) ≤ c`, with `c ≥ 0` | literal `≤ c`, provided the body does not rebind `g` |

A length is never negative, so a literal `≤ c` stays under `c + length`. A
relation to another counter never qualifies, because a literal says nothing about
that counter's value.

Any other write removes the edge from the answer: `++`, `op=`, an assignment
from an expression, or a literal outside the **field's own window**. For example,
`200` stored into an `i8` wraps, and `-1` stored into a `u8` wraps. One such write
poisons the literals beside it. The window is the assignment's target type,
checked per store, and the negation of a floor's `-c` is a checked negation.

The walk visits `body.result` and applies the receiver test of `rebound_fields`:
any receiver (self, a self-alias, a bare binding or a field path), except one typed
against a class that shares no object with the walked one. The later address-escape and
external-write gates still withdraw edges as before.

Guarded by `relational_literal_reset_{covered,uncovered}.axle`, read by
`integration/relational_literal_reset_ir.rs`, and by the `literal_writes` unit
tests. Those tests pair the surviving reset with a store above the ceiling, a
`++`, a non-literal store, and a call barrier, each of which drops the edge.

### Consumption

Stage 2 (`invariant/consume.rs`) seeds the verified set into each method's
elision dataflow. It interns the terms first: a field read only inside a product
such as `self.cap * loadNum` is otherwise never interned, so its edge would not
seed. It then re-injects the set after every barrier. The masked-index chain
composes:

```text
slot  <=  mask  <=  cap − 1  <  cap  ==  keys.length
```

### Static array lengths

A field declared `items : i32[8]` has eight slots in every instance and every
method, and no store can change that. `invariant/static_lengths.rs` therefore
publishes `FieldLen(items) == 8` directly as a pair of edges. It does not infer
or verify them, and they are added after the gates that withdraw an edge naming
a written field.

Without the edges, nothing ties the field's length term to a number. A counter
guarded against the same number (`push` refusing at `count >= 8`) could then not
be related to the buffer. A class with a base is skipped, because its field
indices belong to the flattened layout.

Guarded by `relational_static_field_length_{covered,uncovered}.axle`, read by
`integration/relational_static_field_length_ir.rs`.

### The enabling contract — field-write privacy (E0004)

Inference and verification observe only the class's **own** constructor and
methods. A verified invariant therefore holds only if nothing *outside* the class
can store to the fields it names.

A class field is `private` by default, and `pub` opts out. The field-access
check is made at field resolution in
`hir_builder/expr/access_grp/access.rs`, through
`hir_builder::visibility::is_visible_here`. When the owning class is not declared
in the current module, it emits E0004 (`SemanticError::field_not_visible`). So an
external `map.mask = 100000000` cannot exist. That store would drive the elided
`keys[h & mask]` out of bounds while the engine trusts `mask == cap - 1`.

The write path reaches the same check: `m.mask = 100000000` on a stdlib
`HashMap` is E0004, locked by
`compile_fail/classes/private_field_stdlib_container_write.axle`.

The contract covers private fields only. A `pub` field, and every field to the
class's own methods, is writable through any name, which is why the kill rule
reads the field and never the receiver (see
[dataflow.md](dataflow.md#what-invalidates-a-relation)).

The class's own code is then the complete set of writers, with one caveat.
Verification models only a same-class method it can analyse. A same-class
machine, `native` or generic-template method is skipped by the fixpoint, so
`FieldWrites::externally_written_fields` treats its field rebinds exactly like a
foreign store. For example, a machine cut from `fn evict() { self.cap = 0; self.mask = -1 }`
would otherwise break `mask == cap - 1` unseen, and it would elide `probe`'s
masked read. Guarded by `test_waiting_same_class_mutator_drops_the_invariant`.

This depends on the visibility being carried end to end. `HirField.visibility`
comes from the AST `StructField`. It is exported in the stdlib metadata by
`export_fields` (`axle_stdlib/build_modules/metadata.rs`) and rebuilt on
monomorphisation. A stdlib container's `cap` and `mask` are therefore as private
in user code as in their own module. Without this, the whole class-invariant tier,
on the read path and the write path alike, is unsound. Guarded by
`compile_fail/classes/private_field_stdlib_container_write.axle` and
`compile_pass/oop/private_field_same_class_write.axle`.

The flag that draws this line is `HirFunction::is_template_body`, **not**
`carried_body`:

- `carried_body` says the body was rebuilt from a precompiled generic body. The
  *mutating* ownership transforms must leave such a body alone, and every
  concrete instance has it set.
- Reading `carried_body` here would exclude exactly the classes this tier serves.
  A stdlib container's own invariant would never be derived, so its internal
  `self.data[slot]` could never elide.

Deriving a relation among fields is not an ownership transform, so that contract
does not apply. `HirFunction::is_source_body` is the door both sides ask: the
verifier uses it to select the bodies it checks, and `external_write` uses it to
decide which writers count as checked. A method nobody verifies therefore cannot
also become an invisible writer.

## Soundness discipline

Eliding a guard whose bound is not proven is an out-of-bounds access. So every
rule keeps the check when in doubt:

- an undischarged relation is dropped;
- an unmodelled statement bails the function;
- a non-converged fixpoint elides nothing;
- the pass only ever writes `Elided`.

`close_masks` and the positivity discharge add a bound only when the state
proves the precondition. The anti-OOB integration corpus
(`cargo test -p axle_cli --test integration`) runs the compiled binaries. A wrong
elision surfaces as a crash or a bad exit code, not as a silent pass.

**Mutation detection covers self aliases and non-`self` receivers, on both the
call-barrier path and the direct-store path.** A mutation reaches `self`'s fields
not only through `self.f = …` but also through a self-alias
(`let r = self; r.f = …`), or through another instance of the same class. The
invariant is assumed for every instance.

`cfg.rs` precomputes the self-alias set (`extract::self_alias_locals`). It holds
the locals transitively bound to `self`, over-approximated, since over-killing
only keeps a check. The set is applied symmetrically:

1. A **call** that passes a self, alias or reference-typed bare binding is a
   barrier (`contains_field_barrier`). The exception is a callee summarised as
   writing nothing in its caller's memory and freeing nothing
   (`HirFunction::writes_when_called` is `CalleeWrites::Nothing`, transitively
   over its callees and floored by `purity`). Such a callee cannot rebind a
   field through what it was handed, so the barrier falls only where a proof is
   available. A callee that stores scalars keeps the barrier: the field it
   stores may be the one the relation reads. A callee that may park outranks the
   proof, whatever it was handed (see the field-barrier table in
   [dataflow](dataflow.md)).
2. A **field store** through self or a self-alias seeds the relation
   (`lvalue_term`). A store through **any** receiver, a bare binding or a field
   path (`h.ring.buf = …`) alike, also kills it (`lvalue_overwrite`), and marks
   the method a rebinder (`rebound_fields`); so does the address of the field
   taken through any receiver (`address_escaped_fields`). An aliased or
   other-instance mutator is therefore never skipped by `verify`.

Missing either path leaves a false invariant alive across a mutation. A
reproduced silent OOB is the case `let r = self; r.mask = huge`. Guarded by
`test_self_alias_call_is_a_field_barrier_but_only_when_alias_tracked` and
`test_aliased_self_field_store_drops_the_false_invariant`.

**The grow tier needs a `self` receiver and a barrier-free helper.** A
capacity-doubling call `self.__growTo(self.cap * k)` drives the transfer only when
the receiver (`args[0]`) is `self`. A same-class call `victim.__growTo(self.cap * 2)`
grows `victim`, not `self`, so stamping `t < self.cap'` would be false.

A grow helper is validated only when its body has no self-receiving call
(`graph::field_barrier::body_has_field_barrier`). A sub-call could rebind a buffer
the direct-store scan never sees, which would leave the transfer's exclusion set
unsound. The guard-discharge reassignment gate also drops a guard term whose
address is taken (`&q`), not only one directly reassigned. A store through the
escaped pointer (`*p = …`) would otherwise change the term behind the guard.

**The interprocedural size entry fact fails closed on a mutable world.** The
`n <= recv.size()` a callee assumes at entry (see
[interprocedural.md](interprocedural.md)) holds only when:

- the callee is sealed (`relational::interproc::sealed_callees`): `main` is present, and there
  is no `HirCallTarget::Indirect` or `TraitMethod` call anywhere. A trait call
  resolves through a vtable to the same callee yet escapes the call-site scan, so
  an un-enumerated caller could pass a violating `n`;
- the function is admitted by `EnumeratedCalls`: no function value, override,
  trait slot or exported symbol;
- it is not a C export, and there is no unrecorded caller;
- every site establishes the bound.

It is consumed only for a **non-shrinking** parameter (`is_non_shrinking`). The
loop header re-checks `i < n` against the fixed entry `n`, never against a live
`recv.size()`. A body that shrinks `recv` (`clear`, `pop`, or an `Unknown`
size-effect) could drop `recv.size()` below `n` on a later iteration, and then
read past the end. A parameter reassigned or address-taken in the body
(`mutated_or_addressed_params`) also drops the fact. Guarded by
`relational_interproc_fault_{shrinking_loop,trait_escape_uncovered}` and the
run-corpus sample `_reassigned_uncovered`.

**Machine arithmetic wraps, and the `i128` domain stays sound over it.** Axle
integer `+` and `*` are two's-complement wrapping, with no trap and no `nsw`. The
domain reasons in `i128`. A wrapped operation can break an edge only in its
lower-bound direction: `wrap(a + c) − a ≤ c` still holds, but `a − wrap(a + c) ≤ −c`
can fail once `a + c` exceeds `i64`.

That never yields a wrong elision. Eliding `arr[idx]` requires proving **both**
`idx ≥ 0` and `idx < len` at the same access. `len` is a real array length, and
it is bounded by allocation success: `new T[n]` aborts, with checked `umul`
and `uadd` or the allocator on out-of-memory, as soon as `n·sizeof(T) + header`
cannot be represented. So on any execution that reaches an elided access,
`idx < len` is far below the overflow threshold. The arithmetic that produced
`idx` therefore did not wrap, and the wrap-vulnerable lower bound is validated by
the upper bound the elision already demanded.

The write-path `cap ≥ 1` discharge inherits this argument. It is consumed only
through `mask ≤ cap − 1 < cap == keys.length`. A doubled capacity that would
overflow `i64` is one whose backing `new T[cap]` aborted first, so the corrupted
value never reaches an access.

The one place this co-bound argument does **not** apply is the separate
[`nonneg`](/crates/2-sema/axle_sema_passes/src/hir_analyses/bounds/relational/dataflow/nonneg.rs)
lower-bound witness. A local it proves `≥ 0` is trusted at runtime with **no upper
co-bound**. It feeds, for example, `probed ≥ 0 ⟹ cap ≥ 1`, where `cap` is
unbounded. So only overflow-safe forms may pass, and which forms those are is not
decided here.

`nonneg` evaluates a definition through
[`axle_sema_facts::int::transfers`](/crates/2-sema/axle_sema_facts/src/int/transfers.rs),
which is the one Axle-operator → kernel-transfer table. It reads the verdict from
[`nonneg_facts`](/crates/2-sema/axle_sema_passes/src/hir_analyses/shared/nonneg_facts.rs),
the one non-negativity reader. A proven local is deposited as `[0, +∞)`, which is
the floor the pass proves and all it may claim.

The **wrap frontier** does the refusing in that table, not in a rule written per
pass. `+`, `-`, `*` and `<<` keep their arithmetic interval only when it wholly
fits the result type's window. Two proven locals are each `[0, +∞)`, and their sum
is `[0, +∞)`, which no machine window holds. So `a + b` and `a * b` of two
non-negatives answer ⊤, "nothing proven". With large inputs the sum wraps negative
in one step. The wrapped index would pass the runtime `< len` guard, while the
statically elided `≥ 0` is exactly what the wrap violates.

`/`, `%` and `&` cannot wrap, so they keep their bound. An operand pair that is
genuinely bounded keeps its `+` too, because the fit check has then proven the
wrap away.

One rule stays consumer policy, because no interval reasoning reaches it: the
**counter step** `slf + c`, `c` a non-negative literal. Two arguments admit it,
and both rest on how the program runs, not on the value's range:

| Step | Admitted when | Why it cannot wrap |
|---|---|---|
| `i += c`, `i = i + c`, `i++` | the counter is a 64-bit type, its **starts** (the definitions that do not read it) are bounded above, and `c` is small enough that its repetitions from the highest start to the window's top exceed any run | no run makes that many steps |
| the step of a counted `while` / `for` (`axle_sema_facts::loops::counted`), `c == 1`, header compared in the counter's own type | the loop header found `i < limit` just before, and nothing else in the loop writes `i` | `i` was at most the maximum minus one |

A narrow counter (`i8`, `i16`, `i32`) stepping outside such a loop wraps within a
run and answers ⊤, as does a step of two or more, a second write in the loop, or a
header read in a wider type than the counter. `hir_analyses::bounds::relational::dataflow::guarded_steps`
holds the second row and `nonneg::NonnegPremise::step_cannot_wrap` the first.
The guarded steps are keyed by node id, so only a node a minter issued is admitted:
the synthetic id names every unminted node at once, and recording it would hide
the writes of all of them from the scan.

The margin of the first row is counted from where the counter began, not from
zero. A start close to the maximum wraps on its first step, so the step is
admitted only when every start's interval has a ceiling at least
`INDUCTION_STEPS_NEVER_REACHED · c` below the type's maximum. A start with no
finite ceiling — another proven local, an array length, both `[0, max]` — leaves
no margin and the counter answers ⊤. Guarded by
`tests/samples/compile_pass/bounds/counter_started_near_its_maximum_still_traps.axle`.

**One door, two premises.** The literal seeds of `index_signedness` and this proof
meet in one place, `proven_nonneg_locals(body, premise)`, and every consumer of
"is this local `≥ 0`" reads it. The consumer names the `NonnegPremise` it rests on,
because the counter-step row above is a policy about how long a program runs, and
Axle's `+` wraps:

| Premise | What it admits | Holds |
|---|---|---|
| `ValuesOnly` | the literal seeds, and every local whose definitions the interval table proves non-negative (the guarded loop step included) | on every run |
| `BoundedExecution` | the same, plus the free counter step (`nonneg::NonnegPremise::step_cannot_wrap`) | on every run shorter than the step bound |

| Consumer | Premise | What the set licenses |
|---|---|---|
| `relational` (the solve) | `BoundedExecution` | the `≥ 0` floor edge of a local |
| `fault_lower`, `accessor_coalesce`, `bounds_redundancy` | `BoundedExecution` | dropping the `index < 0` half of a guard |
| `loop_bounds_hoist` | `ValuesOnly` | the `nsw` / `nuw` marks on a covered index |
| `strength_reduce` | `ValuesOnly` | a `Div` / `Mod` by `2^k` lowered to a shift and a mask |

The rule: a consumer whose wrong `≥ 0` changes what the program computes (a
quotient rounded the other way, a flag that turns a wrapped add into poison) asks
for `ValuesOnly`. A counter started near its type's top is negative after one
step, so the free step proves nothing such a consumer may act on. Guarded by
`tests/samples/compile_pass/integers/wrapped_counter_divides_with_signed_rounding.axle`
and `test_nonneg_locals_values_only_refuses_every_self_induction`.

The door, `relational::proven_nonneg_locals` (`bounds/relational/dataflow/nonneg.rs`),
recomputes both engines over the body it is handed. `strength_reduce` runs
before `index_signedness` stamps `HirFunction::nonneg_locals`, and the others run
after rewrites, so a stamp read there would be either absent or stale.

The least fixpoint over definitions is the kernel's `dataflow::grow_fixpoint`. The
pass keeps only the definition and exclusion scan and the monotonicity of the
predicate. That scan must reach the **block tail expression** (`body.result`), not
only `body.stmts`. A demoting write parked in the tail (`{ …; i = i - 100; arr[i] }`)
is a definition site. Missing it would leave `i` wrongly proven `≥ 0`, which
elides a lower bound over a negative index. Guarded by
`test_nonneg_locals_excludes_a_local_demoted_in_the_block_tail`. The
never-more-permissive direction is guarded by
`test_is_nonneg_is_never_more_permissive_than_the_strict_reference` and
`test_is_nonneg_never_proves_a_wrapping_op_over_unbounded_nonnegs`.

## Limits / Uncabled

| Item | State | Where it would plug in |
|---|---|---|
| Seeding `count >= 0` from `new T[count]` | sound (the emitted allocation aborts on a negative count), but not landed: it moves no check in the corpus, because the chain needs `>= 1`, not `>= 0` | `invariant/invariant_solve.rs` seeding, next to the array-alias length equality in `graph/seed.rs` |
| Static-array lengths for a class with a base | not built: the class is skipped because its field indices are the flattened layout's | `invariant/static_lengths.rs`, once the flattened indices are mapped back to the declaring class |
| Same-class machine, `native` or generic-template mutator | skipped by the verifier and counted as an external writer | `FieldWrites::externally_written_fields` in `invariant/external_write.rs` |

## See also

- [`positivity.md`](positivity.md) — the `cap >= 1` floor, the write-path tier that extends this engine with argument preconditions
- [`arraylist-size-cap.md`](arraylist-size-cap.md) — the `len <= cap` tier, the consumer that needs the floor in its grow transfer
- [domain.md](domain.md) — the difference-bound kernel
- [dataflow.md](dataflow.md) — the CFG and transfer
- [interprocedural.md](interprocedural.md) — whole-program fixpoint
- [limits.md](limits.md) — the remaining gaps of the local engine
- [../relational.md](../relational.md) — routing index

# Class invariants and positivity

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
`async`, `native` or generic-template method is skipped by the fixpoint, so
`FieldWrites::externally_written_fields` treats its field rebinds exactly like a
foreign store. For example, `async fn evict() { self.cap = 0; self.mask = -1 }`
would otherwise break `mask == cap - 1` unseen, and it would elide `probe`'s
masked read. Guarded by `test_async_same_class_mutator_drops_the_invariant`.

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

## The positivity tier (write path) — `positivity.rs`

The SwissTable **read** path proves `cap >= 1` locally. `get` and `containsKey`
probe under `while (probed < self.cap)`, and `probed >= 0` gives `cap >= 1`, hence
`mask == cap - 1 >= 0`.

The **write** path (`put`, `__insertRaw`, `HashSet.add`) probes under
`while (true)` with no capacity guard. So `cap >= 1` must be a **class invariant**.
The per-method verifier drops it, because the only rebind, `__rehashInto(newCap)`,
sets `cap = newCap` from an unconstrained parameter.

`positivity_invariants` recovers it with an assume-guarantee fixpoint **with
argument preconditions**. It assumes `cap >= 1`, then discharges at every call
site that the argument bound to the rebinding parameter is itself `>= 1`.

- `positivity_discharge.rs` enumerates the call sites (`all_call_sites_discharge`).
- `positivity.rs` owns the fixpoint and the `>= 1` proof (`expr_ge_one`).
- The constructor is the unconditional base case.

Only `cap >= 1` is produced. `mask >= 0` follows from it together with the
verified `mask == cap − 1`.

### A literal argument arrives under a cast

Sema spells a method argument literal as a **widening cast**, so `__regrow(64)`
reaches the discharge as `64 as i64`. Left in place, that `Cast` makes the
argument unprovable. `cap >= 1` would then never be published, and every masked
index in the class would keep its check.

`expr_ge_one` therefore peels the cast with `HirExpr::peel_widening_int_casts`
before matching. The peel applies only when the inner type fits the outer one:

| Cast | Peeled? | Why |
|---|---|---|
| `64 as i64` (`i32` → `i64`) | yes | the value and its ordering are unchanged |
| `u64 as i64` | no | every value above `i64::MAX` changes |
| `300 as i8` (narrowing) | no | the value can wrap negative |

A refused peel only drops the proof. It costs a check and never drops a real one,
which is the safe direction for a lower bound that authorises a masked index.
Guarded by `relational_growcast_ir` against
`relational_growcast_{literal_covered,unprovable_uncovered}`. Those two samples
differ only in the argument's spelling.

### A mask copied into a local counts

`close_masks` expects the AND's operand to be `self.<field>` syntactically. A
container often writes `let m = self.mask; … h & m` instead. Either operand is a
candidate, since `X & M` lies in `[0, M]` for any `X` once `M >= 0`. The copy's
equality edge (`m == self.mask`, seeded by `seed`) carries the floor across. The
same edge is killed by a rebind of the field, so a stale alias severs the chain
rather than outliving it. Without the alias, the masked access keeps its check.

### A factor decided in a local counts

`HashMap.put` grows by `self.__rehashInto(self.cap * factor)`, where `factor` is a
local that a preceding `if` sets to 4 below a size threshold and to 2 above it.
Read as a literal shape, that product is unproven. The consequence is total:
`cap` loses its floor, `mask == cap − 1` bounds nothing, and every masked index in
the class keeps a check.

`positivity_local::every_written_value` closes this. A local is `>= 1` when
**every** value the body can store into it is. The test is flow-insensitive by
construction, so no ordering of the writes can break the floor. The search depth
is bounded by `MAX_LOCAL_HOPS` (`1`).

The analysis declines, and leaves the field unproven, whenever the stored values
cannot be enumerated from the body alone:

- the local's address is taken (`&x` opens a store channel the sweep cannot see);
- its value is mutated in place (`+=`, `++`);
- it is captured into a closure environment, or a lambda is present at all, since
  both bodies live outside the block;
- it has no initialised declaration.

Taking the address and capturing are refused **structurally**, not by reasoning
about which capture modes exist. Guarded by `relational_growfactor_ir` against
`relational_growfactor_local_{covered,zero}`. In the control sample the
`factor = 0` branch is unreachable at runtime. The pair therefore separates what
can be proven, never what is computed.

### The enabling contract — every incoming edge is a listed one

The discharge is sound only if **every** call into the rebinding setter is
enumerated. That is a property of the program's call graph, not of the method's
name. `hir_analyses::shared::enumerated_calls` answers it: a final binary in
view, no descendant re-declaring the name, no trait slot the method fills, and no
`FnValue`, closure or `address_taken` entry naming it. `rebind_keeps_positive`
(`positivity.rs`) bails unless that holds. `positivity_discharge` then scans
**every** function and lambda in the program, not only the class's own methods.

A scanned `Method { class, method }` call is resolved back to its callee through
`HirProgram::resolve_method`, the one reading of the method tables. It answers
for every method-bearing definition: class, exception, struct and enum. A
resolution that covered only classes would make the calls declared on the other
kinds invisible. A hidden call is the dangerous direction here. `check_call`
lowers `all_ok` only for the sites it sees, so a hidden call passing `0` would
leave the `>= 1` floor certified while the bounds check it discharges stays gone.

Consequently, a public grow helper reached only from inside its own class
(`StrMap.rehashInto(self.cap * 2)`) discharges. A setter with one listable call
that passes `0` does not. The `__`-privacy convention is a sufficient condition
for "every call is enumerated", not a necessary one. Requiring it would cost every
user-written container its floor, so the enumerated call graph is the test
instead. Guarded by `relational_positivity_public_setter_{covered,uncovered}`,
whose two samples differ only in the argument one call site passes. The four
exclusion reasons are covered by `tests::enumerated_calls`.

Privacy is a **stamped HIR field**, not a re-parse of the name.
`HirFunction::visibility` is materialised once at build time from the member name
by `Visibility::of_member_name` (a `__`-prefixed simple name gives `Private`), and
`is_private()` reads it. This is the rule that sema stamps and analyses read a
field (CONV-001), as `HirField::visibility` already does.

The convention is enforced at the ladder itself. An unmarked method belongs to its
class, so an external `map.__rehashInto(0)` is refused with E0004. A widening
marker on a `__` name is refused too. Those two rules keep the stamped field and
the rung one answer. Without the field or the gate, the positivity tier would be
unsound.

### Reading what the engine decided — `AXLE_REL_TRACE=1`

The trace reports every stage that can silently give nothing:

| Line | Says |
|---|---|
| `inv T<class> <stage>: n -> m` | how many invariant edges survived each stage: constructor inference, the assume-guarantee verify, positivity, the external-write retraction, and the address-escape retraction |
| `inv T<class> cand <edge>` / `inv T<class> publish <edge>` | the raw edges in and out. A count alone cannot say whether the one edge an access needs is among them |
| `inv T<class> positivity seeds=… kept=…` | the fields offered as `>= 1`, and those that survived. An empty `kept` disables every masked-index elision in the class, while the relational counts still look healthy |
| `bounds <fn> #seq n<node> … upper= lower= => ELIDED/kept` | the decision at each access, by half. A missing length relation and a missing floor on the index are different bugs with opposite fixes |
| `bounds <fn> #seq n<node> no lifted state` | the access the solver never reached, so no obligation was posed |

The bounds decision is asked through `axle_sema_kernel::bounds::verdict` rather
than `discharge`. `discharge` is `verdict(..).proven()`, so the two answer the
same question. `verdict` keeps the reason that the boolean drops, at no cost to
the decision.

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

- the callee is sealed (`relational::sealed_callees`): `main` is present, and there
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
[`nonneg`](../../../../../crates/2-sema/axle_sema_passes/src/hir_analyses/bounds/relational/dataflow/nonneg.rs)
lower-bound witness. A local it proves `≥ 0` is trusted at runtime with **no upper
co-bound**. It feeds, for example, `probed ≥ 0 ⟹ cap ≥ 1`, where `cap` is
unbounded. So only overflow-safe forms may pass, and which forms those are is not
decided here.

`nonneg` evaluates a definition through
[`axle_hir_facts::int::transfers`](../../../../../crates/2-sema/axle_hir_facts/src/int/transfers.rs),
which is the one Axle-operator → kernel-transfer table. It reads the verdict from
[`nonneg_facts`](../../../../../crates/2-sema/axle_sema_passes/src/hir_analyses/shared/nonneg_facts.rs),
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
| the step of a counted `while` / `for` (`axle_hir_facts::loops::counted`), `c == 1`, header compared in the counter's own type | the loop header found `i < limit` just before, and nothing else in the loop writes `i` | `i` was at most the maximum minus one |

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

## The `ArrayList` `size <= cap` tier — verified *and* consumed

`ArrayList`'s `data[self.len]` and `data[i]` accesses rest on `len <= cap`, a
relation between two **mutable** fields. A pure difference-bound domain cannot
close it. `ArrayList` doubles its capacity (`cap = cap * 2`), and a
multiplication's result differs from the old value by `cap`, which is a variable,
not a constant. So no invariant that involves `cap` survives the grow.

Closing it needs a **grow transfer validated across methods**. At a call
`self.__m(self.F * k)` where the helper `__m` rebinds `F` from that parameter,
and the pre-state proves `F >= 1`, every `t <= F` becomes `t < F'`, since
`F' = F * k >= F + 1`. The transfer excludes the fields `__m` also rebinds, such as
`data.length' == cap'`, which must not become `<` or the state is poisoned.

Every question "does this body rebind `F`?" in the three tiers goes through one
shared walk, `container::field_write`:

- the grow-helper recognition (`grow.rs`);
- the positivity fixpoint's `field_stays_positive` (`positivity.rs`);
- the grow-precondition taint (`grow_precondition.rs`).

`for_each_self_field_write` walks a whole body, and `SelfFieldWrites` serves a
consumer that taints per statement or arm. The walk counts every store form:
`=`, `op=`, and `++` / `--`, classified once by `write()` in
`axle_hir/src/expr/writes.rs`. It applies through `self`, through a proven
self-alias (`let r = self; r.F = …`), through any bare local or parameter, and through
a field path (`h.ring.F = …`); each may be an unseen alias or another instance whose
invariant is assumed. The
receiver test is the one `rebound_fields` applies.

A recognition that read only `self.F = …` would accept
`self.cap = newCap; self.cap -= 1;` as a clean `cap' == newCap` helper, and then
assert `t < cap'` on a body that stores `newCap - 1`. That is a false bound. The
shared walk refuses it, and an aliased rebind counts as a write too. Guarded by the
`relational_rebind_ir` IR test, which pairs `relational_rebind_compound_{covered,uncovered}`,
and by the `grow::tests` unit cases for a compound and a `--` rebind.

The transfer is one of five pieces:

1. **Grow transfer** — described above. It is sound only when it excludes the
   fields the helper also rebinds.
2. **Widening candidate** — `field_edges` also emits `hi <= lo` (`c = 0`), so the
   loose `len <= cap` becomes a candidate. The tight `len <= cap - 8` from the
   constructor is the one `add` breaks.

   > **Unverified:** that `field_edges` emits the `hi <= lo` widening candidate. The
   > candidate query was located, but the emission line was not read.

   Both entry-seed sites **tighten** (take the minimum) rather than `Dbc::set`. An
   overwriting seed would let a looser `mask <= cap` replace a tighter
   `mask <= cap - 1` by arrival order, which would silently break every read-path
   query.
3. **Field-only bound shift** — a self-referential `self.len = self.len + 1` shifts
   `len`'s bounds by `+1` (`len < cap` becomes `len + 1 <= cap`), instead of
   killing them. The shift must be **field-only**. A *local* loop counter
   (`pos = pos + 1` under `while (true)`) would shift-loosen forever and never
   converge. Such a counter needs no shift, since non-negativity and the guard
   already bound it.
4. **`len <= newCap` precondition discharge for `__growTo`**
   (`container/grow_precondition.rs`). `__growTo` sets `cap = newCap` from an
   unconstrained parameter. It re-establishes `len <= cap` at exit only under the
   precondition `len <= newCap`, because its copy loop `data[i] = old[i]`, with
   `i < len`, writes into the `new T[newCap]` buffer.

   The precondition is assumed at entry only when **every** call site discharges
   `len <= arg`. There are two patterns:

   - **scaled**: `arg = self.cap * k` (`add`) gives `len <= cap <= cap * k`, with
     `cap` positive;
   - **guarded**: `arg = q` under `if (q > self.cap)` (`reserve`) gives
     `len <= cap < q`.

   `discharges` requires `seen == ok`. `seen` counts every call to the target, and
   `ok` counts the calls positively discharged. A call the walk cannot reach
   therefore fails the whole discharge.

   **Visibility gate.** The discharge trusts that the class's own methods are the
   complete call-site set. That holds only for a **private** helper, whose rung
   forbids external calls. So `invariant/verify.rs` assumes the precondition only when
   `f.is_private()` is true, reading the stamped `HirFunction::visibility` field and
   never the name. A public method with the grow-helper shape can be called from
   outside with an arbitrary `newCap`. For example, `v.growTo(0)` would shrink the
   buffer under the live length. Its precondition cannot be verified, so it is
   dropped: a kept check, never a wrong elision. This mirrors the positivity tier's
   gate.

   Guarded by `test_grow_precondition_verifies_len_le_cap_{for_add_only_vector,with_guarded_reserve}`
   and the end-to-end pair `relational_grow_precondition_{covered,uncovered}`, which
   differ between a private and a public helper.
5. **Guard-aware positivity for `reserve`.** The guarded pattern of piece 4 needs
   it. `all_call_sites_discharge` (`positivity.rs`) accepts an argument `q` that is
   dominated by `q > self.<positive field>`, since `q > cap >= 0` gives `q >= 1`.
   So `reserve`'s unconstrained `capacity` keeps `cap >= 1`.

   **Soundness gate:** Axle permits reassigning a non-`mut` parameter. Both guarded
   discharges therefore drop a guard whose term is reassigned in the method
   (`Term::reassigned_in`, read off `HirBlock::binding_writes`). Otherwise the
   guard would prove `q_old > cap`, not the value passed. Guarded by `test_grow_precondition_rejects_reassigned_guard_term`.

**End to end.** Piece 4 verifies `len <= cap`, and the consumption side elides the
check. `Term::named_by` and `len_term_of` carry the self-rooted `Field(i)` and
`FieldLen(i)` terms, together with their place-rooted `PlaceField` and
`PlaceFieldLen` generalisations. A guard `i < self.len`, or `i < arr.count` on a
parameter or local, seeds `i − Field(len) ≤ −1`. The kernel `close_over` composes
that through the verified `Field(len) ≤ FieldLen(data)` invariant into
`i − FieldLen(data) ≤ −1`. So `self.data[i]`, recorded with `FieldLen(data)` as its
length key, loses its check.

Guarded by `relational_bound_ir::relational_class_invariant_elides_field_backed_array_index`,
and by the sample pairs `relational_{fieldlen,placefield,placefield_local}_*`. The
covered sample elides, and the control without an upper guard keeps the trap.

### Where the tier stops: the constructor decides

The whole chain rests on `cap >= 1`, and the constructor must establish it. A
literal capacity (`self.cap = 8`) gives it directly. A capacity taken as a
parameter does not, and there the checks are **kept, correctly**. A class that
stores `self.cap = c` without a guard really is out of bounds at `new C(0)`:
`put` sees `len >= cap`, grows to `0 * 2`, and stores into a zero-length buffer.
The runtime guard catches it, and that is exactly the guard the analysis must not
drop.

A class that clamps its own capacity (`if (n < 1) { n = 1; }`) carries the
invariant through the parameter. It then elides everything the literal spelling
does, including the rehash copy loop `oldKeys[s]` under `s < oldCap`. That bound
exists only as `oldCap == cap == keys.length == oldKeys.length`, across a rebind
of **both** fields it was captured from. This shape needs no separate mechanism.
`seed.rs`'s array-alias length equality supplies the last link, and
`eliminate_key` with `Payload::projects` materialises the retired relations before
the rebind kills them.

The seed is gated on the value's **type denoting a buffer**
(`HirType::peel_array().is_some() || peel_pointer().is_some()`), never on the
array spelling. A grow helper writes its new buffer through a local, and
`let nd : i8[] = new i8[n]` lowers that local to `i8*`. A test on the spelling
would pass for the constructor's direct `self.data = new T[…]` and fail for every
rebind that goes through a temporary, which is the shape every grow helper has.
Losing the seed there costs the whole class invariant. With no edge tying
`FieldLen(data)` to the new capacity, the exit carries no relation, and every
candidate that names either term is withdrawn.

The seed is sound because the two names denote one buffer at the moment of the
bind. Each side's length is killed independently when its own name is rebound.
`self.data = new T[…]` drops `FieldLen(data)` and leaves `Len(oldData)`, which is
correct: `oldData` still points at the old buffer.

Guarded by `relational_ctor_capacity_{covered,uncovered}` and
`relational_bound_ir::relational_ctor_capacity_positivity_carries_through_a_constructor_parameter`.
Both samples are compiled and run by the integration corpus. The control's
surviving traps are the expected result.

## Limits / Uncabled

| Item | State | Where it would plug in |
|---|---|---|
| Seeding `count >= 0` from `new T[count]` | sound (the emitted allocation aborts on a negative count), but not landed: it moves no check in the corpus, because the chain needs `>= 1`, not `>= 0` | `invariant/invariant_solve.rs` seeding, next to the array-alias length equality in `graph/seed.rs` |
| Static-array lengths for a class with a base | not built: the class is skipped because its field indices are the flattened layout's | `invariant/static_lengths.rs`, once the flattened indices are mapped back to the declaring class |
| Field-write visibility on the `lvalue.rs` write path | **Unverified** whether the write path reaches the same check | `hir_builder/expr/access_grp/lvalue.rs` |
| Public grow helper whose callers cannot be listed | the precondition is not assumed: the guard is kept, never elided wrongly | `container/grow_precondition.rs`, private-helper gate |
| A factor decided across more than one local binding | not proven: the search is bounded to one hop | `container/positivity.rs`, `MAX_LOCAL_HOPS` |
| Same-class `async`, `native` or generic-template mutator | skipped by the verifier and counted as an external writer | `FieldWrites::externally_written_fields` in `invariant/external_write.rs` |

> **Unverified:** the `AXLE_REL_TRACE` line formats were not checked against the trace writer.

## See also

- [domain.md](domain.md) — the difference-bound kernel
- [dataflow.md](dataflow.md) — the CFG and transfer
- [interprocedural.md](interprocedural.md) — whole-program fixpoint
- [limits.md](limits.md) — the remaining gaps of the local engine
- [../relational.md](../relational.md) — routing index

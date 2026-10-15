# Class invariants and positivity

## Class invariants — `invariant.rs`

A container's `self.keys[slot]` rests on facts no *local* analysis proves. This
is a two-stage engine, computed per class (`class_invariants`), **compute-only**
(nothing here stamps HIR).

**Inference** runs the field-term dataflow over the constructor and reads the
field-to-field relations proven at its exit — the candidate set (`field_edges`).
Because the query is transitive, `mask == cap - 1` (via the ctor argument `n`) is
captured even though `n` is not a field. Each pair also yields a **widening**
candidate `hi <= lo` (`c = 0`) alongside the tight bound, so a relation that
holds loosely across a growing field (`len <= cap`, not the ctor's `len <= cap - 8`)
is available to check.

**Verification** (`verify`) is an assume-guarantee fixpoint: a candidate is kept
only if *every* method re-establishes it at *every* exit, assuming the current
set at entry and re-injecting it after each `mut self` barrier (a sibling call,
inductively assumed to preserve it). A method that never **rebinds** a field the
invariant names is skipped wholesale — which lets a container verify despite a
`get`/probe loop the CFG cannot model. An unmodellable rebinding method drops the
edges naming a field it rebinds — unless every write into that field is an
integer literal the edge already admits (`literal_writes`): `self.count = 0`
inside a method the CFG refuses still keeps a ceiling on `count`, because wherever
the store sits the field holds either its entry value or that constant. Sound by
omission.

**Static array lengths** (`static_lengths`) are stated directly rather than
inferred or verified: `items : i32[8]` fixes `FieldLen(items) == 8` in the type,
so the two edges are added after the gates that drop an edge naming a written
field, and no store can change a length the type fixes.

> **Load-bearing detail:** `rebound_fields` must walk `body.result`, not just
> `body.stmts` — sema parks a block's last statement (`self.len = self.len + 1`)
> in the tail. Missing it leaves a rebinding method unverified, so a
> constructor-only relation (`len == 0`) survives as a *false* invariant
> `len <= 0`. Locked by
> `test_tail_statement_rebind_is_verified_so_no_false_nonpositive_invariant`.

**A reset the solver cannot follow** (`invariant/literal_writes.rs`). When the
CFG builder refuses a method — a `try`, a `synchronized`, a `super` call or a
nested item; `if` / `while` / `do` / `for` / `for-of` are all modelled, and a
`defer` is taken over by `drop_insertion` and gone before this phase — an edge
naming a field it rebinds survives only if the body proves it without being
modelled: every write to that field is a store of an integer *literal* the edge
admits, and the body holds no field barrier (`body_has_field_barrier` — a call
receiving `self`, a lambda, an address taken).

Three edge shapes qualify: a ceiling `f - Zero <= c` (literal `<= c`), a floor
`Zero - f <= c` (literal `>= -c`), and a counter against an array length
`f - FieldLen(g) <= c` with `c >= 0` (a length is never negative, so a literal `<= c`
stays under `c + length`) provided the body does not rebind `g`. A relation to
another counter never qualifies — the literal says nothing about that counter's
value.

Any other write to the field removes it from the answer: `++`, `op=`, an
assignment from an expression, or a literal outside the **field's own window**
(`200` into an `i8`, `-1` into a `u8`, which the field stores wrapped). One such
write poisons the literals beside it. The window is the assignment's type (the
target's), checked per store, and a floor's `-c` is a checked negation.

The walk visits `body.result` and applies the receiver test of `rebound_fields`
(self, self-alias, any bare binding); the later address-escape and
external-write gates still withdraw edges as before.

Guards: `relational_literal_reset_{covered,uncovered}.axle` read by
`integration/relational_literal_reset_ir.rs`, and the `literal_writes` unit
tests, which pair the surviving reset with a store above the ceiling, a `++`, a
non-literal store and a call barrier that each drop it.

**Consumption** (Stage 2, `consume.rs`) seeds the verified set into each method's
elision dataflow (interning the terms — a field only read inside a product like
`self.cap * loadNum` is otherwise never interned, so its edge would not seed) and
re-injects it after every barrier. The masked-index chain then composes:
`slot <= mask <= cap - 1 < cap == keys.length`.

**Static-array lengths** (`invariant/static_lengths.rs`) are the one family of
edges that needs neither inference nor verification. A field declared
`items : i32[8]` has eight slots in every instance and every method, and no
store can change that, so `FieldLen(items) == 8` is published as a pair of
edges *after* the gates that withdraw an edge naming a written field. Without
it nothing ties the field's length term to a number, and a counter guarded
against the same number (`push` refusing at `count >= 8`) cannot be related to
the buffer: the engine's own widening candidate `count <= items.length` needs
the constructor's `count == 0` and the length to be comparable. A class with a
base is skipped, its field indices being the flattened layout's. Guards:
`relational_static_field_length_{covered,uncovered}.axle` read by
`integration/relational_static_field_length_ir.rs`, seen red with the edges
withdrawn.

### The enabling contract — field-write privacy (E0004)

Inference/verification only observe the class's *own* constructor and methods, so a verified invariant
holds only if nothing *outside* the class can store to the fields it names. A
class field is `private` by default (`pub` opts out); the field-access **and**
field-write paths both enforce it (`enforce_field_visibility` in
`hir_builder/expr/access_grp/{access,lvalue}.rs`), emitting E0004 when the owning
class was not declared in the current module. So an external
`map.mask = 100000000` — which would drive the elided `keys[h & mask]` out of
bounds while the engine trusts `mask == cap - 1` — cannot exist, and the class's
own code is the *complete* set of writers — **with one caveat**: verification
only models a same-class method it can analyse. A same-class **`async` / `native`
/ generic-template** method is skipped by the fixpoint, so
`FieldWrites::externally_written_fields` treats its field rebinds exactly like a foreign
store (an `async fn evict() { self.cap = 0; self.mask = -1 }` would otherwise
break `mask == cap - 1` invisibly and elide `probe`'s masked read — a silent
OOB). Locked by `test_async_same_class_mutator_drops_the_invariant`. This rests on the visibility being
carried end-to-end: `HirField.visibility` (from the AST `StructField`) is exported
in the stdlib metadata (`export_fields`) and rebuilt on monomorphisation, so a
stdlib container's `cap`/`mask` are as private in user code as in their own
module. Without this, the whole class-invariant tier — read path and write path
alike — is unsound. Locked by
`compile_fail/classes/private_field_stdlib_container_write.axle` (was a SIGSEGV)
and `compile_pass/oop/private_field_same_class_write.axle`.

The flag that draws this line is `is_template_body`, **not** `carried_body`. The
latter says the body was reconstructed from a precompiled `generic_body`, so the
*mutating* ownership transforms must leave it alone — and it is true of every
concrete instance too. Reading it here excluded exactly the classes this tier
exists for: a stdlib container's own invariant was never derived, so its
internal `self.data[slot]` could never elide. Deriving a relation among fields is
not an ownership transform, so that contract does not apply.
`HirFunction::is_source_body` is the door both sides ask — the verifier selecting
the bodies it checks and `external_write` deciding which writers count as
checked — so a method nobody verifies does not also become invisible as a writer.

## The positivity tier (write path) — `positivity.rs`

The SwissTable **read** path proves `cap >= 1` locally: `get`/`containsKey`
probe under `while (probed < self.cap)`, and `probed >= 0` gives `cap >= 1`,
hence `mask == cap - 1 >= 0`. The **write** path (`put` / `__insertRaw` /
`HashSet.add`) probes under `while (true)` with no capacity guard, so `cap >= 1`
must be a **class invariant**. The per-method verifier drops it because the only
rebind, `__rehashInto(newCap)`, sets `cap = newCap` from an unconstrained
parameter.

`positivity_invariants` recovers it by an **assume-guarantee fixpoint with
argument preconditions**: assume `cap >= 1`, then discharge, at every call site,
that the argument bound to the rebinding parameter is itself `>= 1`. The call
sites are enumerated by `positivity_discharge.rs`; `positivity.rs` owns the
fixpoint and the `>= 1` proof itself. The constructor is the unconditional base
case. Only `cap >= 1` is produced — `mask >= 0` follows from it plus the verified
`mask == cap - 1`.

### A literal argument arrives under a cast

Sema spells a method argument literal as a **widening cast**, so `__regrow(64)`
reaches the discharge as `64 as i64`. Left in place that `Cast` makes the argument
unprovable, `cap >= 1` is never published (`positivity seeds=[…] kept=[]`), and
every masked index in the class keeps its check. `expr_ge_one` therefore peels a
`Cast` with `decompose::peel_widening_int_cast` before matching: a widening cast
maps each source value to itself, so `x as T >= 1` holds exactly when `x >= 1`
does, and the peeled operand is proven under the identical condition. The peel
refuses a same-width `u64 as i64` (not widening — it changes everything above
`i64::MAX`) and a narrowing cast, which can wrap a non-negative operand negative
(`300 as i8`); a refused peel only drops the proof, so it costs a check and never
drops a real one — the safe direction for a lower bound that authorises a masked
index. Locked by `relational_growcast_ir` against
`relational_growcast_{literal_covered,unprovable_uncovered}`, whose two samples
differ only in the argument's spelling.

### A mask copied into a local counts

`close_masks` wanted the AND's operand to
be `self.<field>` syntactically, and a container routinely writes
`let m = self.mask; … h & m`. Either operand is a candidate — `X & M` lies in
`[0, M]` for any `X` once `M >= 0` — and the copy's equality edge (`m == self.mask`,
seeded by `seed`) is what carries the floor across. That same edge is what a
rebind of the field kills, so a stale alias severs the chain instead of outliving
it. On `strmap_intensive` this is the difference between 26 and 11 `panic_oob` at
`-O0`.

### A factor decided in a local counts

`HashMap.put` grows by
`self.__rehashInto(self.cap * factor)`, where `factor` is a local a preceding
`if` sets to 4 below a size threshold and 2 above it. Read as a literal shape
that product is unproven, and the consequence is total: `cap` loses its floor,
`mask == cap - 1` bounds nothing, and every masked index in the class keeps a
check — a growth policy rewritten with no behavioural change, silently paying for
it. `positivity_local::every_written_value` closes that: a local is `>= 1` when
**every** value the body can store into it is, which is flow-insensitive by
construction (no ordering of the writes can break the floor) and bounded by
`MAX_LOCAL_HOPS`. It declines — leaving the field unproven, so the check stays — whenever the set
of stored values is not enumerable from the body alone: the local's address is
taken, its value is mutated in place (`+=`, `++`), it is captured into a closure
environment or a lambda is present at all (both bodies live outside the block), or
it has no initialised declaration. The two channels that hand a local's storage to
unreadable code — taking its address and capturing it — are refused
*structurally*, not by reasoning about which `CaptureMode`s exist. Locked by
`relational_growfactor_ir` against `relational_growfactor_local_{covered,zero}`,
where the control's `factor = 0` branch is *unreachable at runtime*: what the
pair separates is what can be proven, never what is computed.

### The enabling contract — every incoming edge is a listed one

The discharge is
sound only if *every* call into the rebinding setter is enumerated, and that is a
property of the program's call graph, not of the method's name:
`hir_analyses::enumerated_calls` answers it — a final binary in view, no
descendant re-declaring the name, no trait slot the method fills, and no `FnValue`
/ closure / `address_taken` entry naming it. `rebind_keeps_positive` bails unless
that holds, and `positivity_discharge` then scans **every** function and lambda in
the program, not the class's own methods.

Resolving a scanned `Method { class, method }` call back to its callee goes
through `HirProgram::resolve_method`, the one reading of the method tables — it
answers for every method-bearing definition (class, exception, struct, enum). A
resolution that covered only `HirTypeDef::Class` would make the calls declared on
the others invisible, and an invisible call is not the conservative direction
here: `check_call` lowers `all_ok` only for the sites it sees, so a hidden call
passing `0` would leave the `>= 1` floor certified and the bounds check it
discharges gone.

So a *public* grow helper reached only from inside its own class
(`StrMap.rehashInto(self.cap * 2)`) discharges, while a setter with one listable
call passing `0` does not — which is the fact that was wanted all along. The
`__`-privacy reading (the rung confines the callers of a `__` method) was a sufficient
condition standing in for the necessary one, and it cost every user-written
container its floor. Locked by `relational_positivity_public_setter_{covered,
uncovered}`, whose two samples differ only in the *argument* one call site
passes, and by `tests::enumerated_calls` on the four exclusion reasons.

Privacy is a **stamped HIR field**, not a re-parse of the name:
`HirFunction::visibility` is materialised once at build by `HirFunctionBuilder`
via `Visibility::of_member_name` (a `__`-prefixed simple name ⇒ `Private`), and
`is_private()` reads it — the "sema stamps, analyses read a field" contract
(CONV-001), mirroring `HirField::visibility` and the move `HirFunctionKind` made
off name-reparsing. The convention's enforcement point is the ladder itself: an
unmarked method is its class's own, so an external `map.__rehashInto(0)` is
refused (E0004) — and a widening marker on a `__` name is refused too, which is
what keeps the stamped field and the rung one answer. The class's own methods
are therefore the *complete*
call-site set. Without either the field or the gate, the positivity tier is unsound.

### Reading what the engine decided — `AXLE_REL_TRACE=1`

The trace reports every stage that can silently give nothing:

| line | says |
|---|---|
| `inv T<class> <stage>: n -> m` | how many invariant edges survived the ctor inference, the assume-guarantee verify, positivity, the external-write retraction and the address-escape retraction |
| `inv T<class> cand <edge>` / `inv T<class> publish <edge>` | the raw edges in and out — a count alone cannot say whether the *one* edge an access needs is among them |
| `inv T<class> positivity seeds=… kept=…` | the fields offered as `>= 1` and those that survived; an empty `kept` disables every masked-index elision in the class while the relational counts still look healthy |
| `bounds <fn> #seq n<node> … upper= lower= => ELIDED/kept` | the decision at each access, by half — a missing length relation and a missing floor on the index are different bugs wanting opposite fixes |
| `bounds <fn> #seq n<node> no lifted state` | the access the solver never reached, so no obligation was posed at all |

The bounds decision is asked through `axle_sema_kernel::bounds::verdict` rather
than `discharge`. The two are the same question — `discharge` *is*
`verdict(..).proven()` — so the trace costs the decision nothing and keeps the
reason, which the boolean drops.

## Soundness discipline

Eliding a guard whose bound is not proven is an out-of-bounds access, so every
rule keeps the check when in doubt: an undischarged relation is dropped, an
unmodelled statement bails the function, a non-converged fixpoint elides nothing,
and the pass only ever writes `Elided`. `close_masks` / the positivity discharge
add a bound *only* when the state genuinely proves the precondition. The
anti-OOB integration corpus (`axle_cli --test integration`) runs the compiled
binaries — a wrong elision surfaces as a SIGSEGV / bad exit code, not a silent
green.

**Mutation detection covers self *aliases* and non-`self` receivers — on both
the call-barrier AND the direct-store path.** A mutation reaches `self`'s fields
not only through a syntactic `self.f = …` but through a self-alias
(`let r = self; r.f = …`) or another instance of the same class (the invariant
is assumed for *every* instance). `cfg.rs` precomputes the self-alias set
(`extract::self_alias_locals` — locals transitively bound to `self`,
over-approximated since an over-kill only keeps a check) and applies it
*symmetrically*: (1) a **call** passing a self / alias / reference-typed bare
binding is a barrier (`contains_field_barrier`), **unless** the callee's stamped
purity proves it writes nothing and frees none (`memory_effect.writes_nothing()`
*and* `no_free`) — a proof the callee cannot rebind a field through what it was
handed, so the barrier falls only where it stood for a missing proof; (2) a
**field store** through self / a self-alias
seeds the relation (`lvalue_term`) while a store through *any* bare-local receiver
also **kills** it (`lvalue_binding`) and marks the method a rebinder
(`rebound_fields`), so an aliased or other-instance mutator is never wrongly
*skipped* by `verify`. Missing either path leaves a false invariant alive across
a mutation — a **reproduced silent OOB** (`let r = self; r.mask = huge`). Locked
by `test_self_alias_call_is_a_field_barrier_but_only_when_alias_tracked` and
`test_aliased_self_field_store_drops_the_false_invariant`.

**The grow tier requires a `self` receiver and a barrier-free helper.** A
capacity-doubling call `self.__growTo(self.cap * k)` drives the transfer only
when the receiver (`args[0]`) is `self` — a same-class `victim.__growTo(self.cap
* 2)` grows `victim`, not `self`, so stamping `t < self.cap'` would be false. And
a grow helper is validated only when its body has no self-receiving call
(`graph::field_barrier::body_has_field_barrier`): a sub-call could rebind a buffer the
direct-store scan never sees, leaving the transfer's exclusion set unsound. The
Pattern-B guard-discharge's reassignment gate also drops a guard term whose
address is taken (`&q`), not only one directly reassigned — `*p = …` through the
escaped pointer would otherwise change it behind the guard.

**The interprocedural size entry-fact fails closed on a mutable world.** The
`n <= recv.size()` a callee assumes at entry (see [interprocedural.md](interprocedural.md))
holds only for a **sealed callee** (`relational::sealed_callees`) — `main` present,
no `HirCallTarget::Indirect` *or* `TraitMethod` call anywhere (a trait call resolves
via vtable to the same callee yet escapes `collect_call_sites`, so an
un-enumerated caller could pass a violating `n`), the function admitted by
`EnumeratedCalls` (no function value, override, trait slot or exported symbol),
not a C export, and no unrecorded caller — and only when *every* site
establishes the bound. It is consumed only for a **non-shrinking** parameter
(`is_non_shrinking`): the loop header re-checks `i < n` against the *fixed* entry
`n`, never a live `recv.size()`, so a body that shrinks `recv` (`clear` / `pop`,
an `Unknown` size-effect) could drop `recv.size()` below `n` on a later iteration
and read past the end. A parameter reassigned or address-taken in the body
(`mutated_or_addressed_params`) drops the fact too. Locked by
`relational_interproc_fault_{shrinking_loop,trait_escape_uncovered}` and the
run-corpus `_reassigned_uncovered` tripwire.

**Machine arithmetic wraps, and the i128 domain stays sound over it.** Axle
integer `+`/`*` are two's-complement **wrapping** (no trap, no `nsw`), while the
domain reasons in i128. A wrapped operation can only break an edge in its
*lower-bound* direction — `wrap(a + c) − a ≤ c` still holds, but `a − wrap(a + c)
≤ −c` can fail once `a + c` exceeds `i64`. That never yields a wrong elision,
because eliding `arr[idx]` requires proving **both** `idx ≥ 0` *and* `idx < len`
at the *same* access, and `len` is a real array length: it is bounded by
allocation success, since `malloc<T>(n)` aborts (checked `umul`/`uadd`, or the
allocator on OOM) the moment `n·sizeof(T) + header` is unrepresentable or
unsatisfiable. So on any execution reaching an elided access `idx < len < 2^48`
— far below the overflow threshold — the arithmetic that produced `idx` did not
wrap, and the wrap-vulnerable lower bound is validated by the upper bound the
elision already demanded. The write-path `cap ≥ 1` discharge inherits this: it is
consumed only through `mask ≤ cap − 1 < cap == keys.length`, so a doubled
capacity that would overflow `i64` is precisely one whose backing `malloc(cap)`
aborted first — the corrupted value never reaches an access.

The one place this co-bound argument does **not** apply is the separate
[`nonneg`](../../../../../crates/2-sema/axle_sema/src/hir_analyses/bounds/relational/dataflow/nonneg.rs)
lower-bound witness: a local it proves `≥ 0` is trusted at runtime with **no
upper co-bound** (it feeds e.g. `probed ≥ 0 ⟹ cap ≥ 1`, where `cap` is
unbounded). So only overflow-safe forms may pass — and *which* forms those are
is not decided here. `nonneg` evaluates a definition through
[`axle_hir_facts::int::transfers`](../../../../../crates/2-sema/axle_hir_facts/src/int/transfers.rs),
the one Axle-operator → kernel-transfer table, and reads the verdict off
[`nonneg_facts`](../../../../../crates/2-sema/axle_sema/src/hir_analyses/shared/nonneg_facts.rs),
the one non-negativity reader. A proven local is deposited as `[0, +∞)` — the
floor the pass proves and all it may claim.

The **wrap frontier** then does the refusing, in the table rather than in a rule
written per pass: `+`, `-`, `*` and `<<` keep their arithmetic interval only when
it wholly fits the result type's window. Two proven locals are `[0, +∞)` each,
their sum is `[0, +∞)`, and no machine window holds it — so `a + b` and `a * b`
of two non-negatives answer ⊤, "nothing proven". That is the verdict a reproduced
OOB paid for: with large inputs the sum wraps negative in one step, and the
wrapped index passes the runtime `< len` guard while its statically-elided
`≥ 0` is exactly what the wrap violates. `/`, `%` and `&` cannot wrap and keep
their bound; an operand pair that is genuinely *bounded* keeps its `+` too,
because the fit check has then actually proven the wrap away.

One rule stays consumer policy, because no interval reasoning reaches it: the
**self-induction step** `slf + c` (`c` a non-negative literal), a loop counter
that wraps only after ~2^63 increments. The argument is about bounded execution,
not about the value's range, and it is named as such at the single site that
makes it.

The least fixpoint over definitions is the kernel's `dataflow::grow_fixpoint`;
what stays in the pass is the def/exclusion scan and the monotonicity of the
predicate. That scan must reach the **block tail expression** (`body.result`),
not only `body.stmts`: a demoting write parked in the tail
(`{ …; i = i - 100; arr[i] }`) is a definition site, and missing it leaves `i`
wrongly proven `≥ 0` — the elided lower bound over a negative index. Locked by
`test_nonneg_locals_excludes_a_local_demoted_in_the_block_tail`; the
never-more-permissive direction is locked by
`test_is_nonneg_is_never_more_permissive_than_the_strict_reference` and
`test_is_nonneg_never_proves_a_wrapping_op_over_unbounded_nonnegs`.

## The `ArrayList` `size <= cap` tier — verified *and* consumed

`ArrayList`'s `data[self.len]` / `data[i]` accesses rest on `len <= cap`, a
relation between two *mutable* fields. It is **not** closable in a pure
difference-bound domain: `ArrayList` doubles capacity (`cap = cap * 2`), and a
multiplication's result differs from the old value by `cap` (a *variable*), not
a constant — so no `cap`-involving invariant survives the grow. Closing it needs
a **cross-method-validated grow transfer**: at `self.__m(self.F * k)` where the
helper `__m` rebinds `F` from that parameter, and the pre-state proves `F >= 1`,
every `t <= F` becomes `t < F'` (since `F' = F * k >= F + 1`), *excluding* the
fields `__m` also rebinds (`data.length' == cap'`, not `< cap'`, else the state
is poisoned).

Every "does this body rebind `F`?" question in the three tiers — the
grow-helper recognition (`grow.rs`), the positivity fixpoint's
`field_stays_positive` (`positivity.rs`) and the grow-precondition taint
(`grow_precondition.rs`) — goes through **one** shared walk,
`container::field_write` — `for_each_self_field_write` over a whole body,
`SelfFieldWrites` for a consumer that taints per statement or arm. It counts
every store form the language has — `=`,
`op=`, `++`/`--` (classified once by `write()` in
`axle_hir/src/expr/writes.rs`) — through `self`, a proven self-alias
(`let r = self; r.F = …`) or any bare local/param (an unseen alias, or another
instance whose invariant is assumed), the same receiver test the invariant
fixpoint's `rebound_fields` applies. A recognition reading only `self.F = …`
would accept `self.cap = newCap; self.cap -= 1;` as a clean `cap' == newCap`
helper and assert `t < cap'` on a body that stores `newCap - 1` — a false bound.
The shared walk refuses it, and an aliased rebind counts as a write too. Locked
by the `relational_rebind_ir` IR guard, pairing
`relational_rebind_compound_{covered,uncovered}`, and by the `grow::tests` unit
cases for a compound and a `--` rebind.

The transfer is one of **five** pieces:

1. **Grow transfer** (above) — sound only when it *excludes* the fields the
   helper also rebinds.
2. **Widening candidate** — `field_edges` also emits `hi <= lo` (c = 0), so the
   loose `len <= cap` (not the ctor's tight `len <= cap - 8`, which `add`
   breaks) is a candidate. Both entry-seed sites **tighten** (min) rather than
   `Dbc::set`: an overwriting seed would let the looser `mask <= cap` clobber the
   tighter `mask <= cap - 1` by arrival order, silently breaking every read-path
   query.
3. **Field-only bound-shift** — a self-referential `self.len = self.len + 1`
   shifts `len`'s bounds by `+1` (`len < cap` → `len + 1 <= cap`) instead of
   killing them. **Must be field-only**: a *local* loop counter (`pos = pos + 1`
   under `while (true)`) shift-loosens forever and never converges (and needs no
   shift — nonneg + the guard bound it).
4. **`len <= newCap` precondition discharge for `__growTo`
   (`grow_precondition.rs`)** — `__growTo` rebinds `cap = newCap`
   from an unconstrained param, so it re-proves `len <= cap` at exit only under
   the precondition `len <= newCap` (its copy loop `data[i] = old[i]`, `i < len`,
   into the `malloc(newCap)` buffer). Assumed at entry iff *every* call site
   discharges `len <= arg`, by two patterns: **scaled** — `arg = self.cap * k`
   (`add`) ⟹ `len <= cap <= cap*k` (`cap` positive); **guarded** — `arg = q`
   under `if (q > self.cap)` (`reserve`) ⟹ `len <= cap < q`. A `seen == ok`
   count (every target call vs the ones positively discharged) makes a call the
   walk cannot reach fail the whole discharge. **Soundness gate (visibility):**
   the discharge trusts that the class's own methods are the *complete* call-site
   set — true only for a **private** helper (its rung forbids an external call), so
   `invariant.rs` assumes the precondition only when `f.is_private()` (the stamped
   `HirFunction::visibility` field, never re-derived from the name). A *public*
   method matching the grow-helper shape is reachable from outside with an
   arbitrary `newCap` (`v.growTo(0)` shrinking the buffer under the live length),
   so its precondition is unverifiable and is dropped — a kept check, never a
   wrong elision (a silent OOB otherwise). This mirrors the positivity tier's
   identical gate. Locked by `test_grow_precondition_verifies_len_le_cap_
   {for_add_only_vector,with_guarded_reserve}` and the e2e
   `relational_grow_precondition_{covered,uncovered}` (private vs public helper).
5. **Guard-aware positivity for `reserve`** (piece 4's guarded pattern needs
   it): `all_call_sites_discharge` (`positivity.rs`) accepts an argument `q`
   dominated by `q > self.<positive field>` (`q > cap >= 0` ⟹ `q >= 1`), so
   `reserve`'s unconstrained `capacity` keeps `cap >= 1`. **Soundness gate:** Axle permits reassigning a non-`mut` param, so
   both guarded discharges drop a guard whose term is reassigned in the method
   (`extract::reassigned_terms`) — else the guard proved `q_old > cap`, not the
   value passed. Locked by `test_grow_precondition_rejects_reassigned_guard_term`.
   **End to end.** Piece 4 *verifies* `len <= cap`; the consumption side
   *elides*. `binding_term` / `len_term_of` carry the
   self-rooted `Field(i)` / `FieldLen(i)` terms **and** their place-rooted
   `PlaceField` / `PlaceFieldLen` generalisations, so a guard `i < self.len` (or
   `i < arr.count` on a parameter / local) seeds `i − Field(len) <= −1`, which the
   kernel `close_over` composes through the verified `Field(len) <= FieldLen(data)`
   invariant into `i − FieldLen(data) <= −1` — and `self.data[i]` (recorded with
   `FieldLen(data)` as its length key) drops its check. Guarded by
   `relational_bound_ir::relational_class_invariant_elides_field_backed_array_index`
   and the sample pairs `relational_{fieldlen,placefield,placefield_local}_*`
   (covered elides, the no-upper-guard control keeps the trap).

Pieces 1–5 (invariant side) and the consumption last mile are all in force.

### Where the tier stops: the constructor decides

The whole chain rests on `cap >= 1`, and **that is the constructor's to
establish**. A literal capacity (`self.cap = 8`) gives it for free. A capacity
taken as a parameter does not, and there the checks are **kept — correctly, not
missed**: a class that stores `self.cap = c` unguarded really is out of bounds
at `new C(0)`, because `put` sees `len >= cap`, grows to `0 * 2`, and stores
into a zero-length buffer. The runtime guard catches it, which is precisely the
guard the analysis must not drop.

A class that clamps its own capacity (`if (n < 1) { n = 1; }`) carries the
invariant through the parameter and elides everything the literal spelling does
— including the rehash copy loop `oldKeys[s]` under `s < oldCap`, whose bound
exists only as `oldCap == cap == keys.length == oldKeys.length` across a rebind
of *both* fields it was captured from. That shape needs no separate mechanism:
`seed.rs`'s array-alias length equality supplies the last link and
`eliminate_key` + `Payload::projects` materialise the retired ones before the
rebind kills them.

That seed is gated on the value's **type denoting a buffer**
(`HirType::peel_array().is_some() || peel_pointer().is_some()`), never on the
array spelling. A grow helper writes its new buffer through a local, and
`let nd : i8[] = malloc<i8>(n)` lowers that local to `i8*` — so a test for the
spelling passes on the constructor's direct `self.data = malloc(…)` and fails on
every rebind that goes through a temporary, which is the shape every grow helper
has. Losing it there costs the whole class invariant: with no edge tying
`FieldLen(data)` to the new capacity, the exit carries no relation at all and
every candidate naming either term is withdrawn.

The seed is sound because the two names denote one buffer at the moment of the
bind, and each side's length is killed independently when *its* name is rebound —
`self.data = malloc(…)` drops `FieldLen(data)` and leaves `Len(oldData)`, which
is right: `oldData` still points at the old buffer.

Pinned by `relational_ctor_capacity_{covered,uncovered}` +
`relational_bound_ir::relational_ctor_capacity_positivity_carries_through_a_constructor_parameter`,
which measures the boundary rather than a tier: both samples run and return 55,
and the control's surviving traps are the correct answer.

Measured and **not** landed: seeding `count >= 0` from `malloc<T>(count)` (sound
— the emitted allocation aborts on a negative count) moves nothing here or on
`dijkstra_heap`, because what the chain lacks is `>= 1`, not `>= 0`.

## See also

- [domain.md](domain.md) — the difference-bound kernel
- [dataflow.md](dataflow.md) — the CFG and transfer
- [interprocedural.md](interprocedural.md) — whole-program fixpoint
- [limits.md](limits.md) — measured limits and remaining gaps
- [../relational.md](../relational.md) — routing index

# The positivity tier (write path)

**What.** The `cap >= 1` floor of a container's capacity, published as a class invariant for the write path.

**Why.** The write path probes under `while (true)` with no capacity guard, so `mask >= 0` on a masked index needs `cap >= 1`, and the per-method verifier cannot establish it.

**How.** `positivity_invariants` assumes the floor at every method entry and discharges it at every call site that rebinds the field.

| In the code | File (under `bounds/relational/container/`) | Entry point |
|---|---|---|
| the fixpoint and the `>= 1` proof | `positivity.rs` | `positivity_invariants`, `expr_ge_one` |
| the call-site half | `positivity_discharge.rs` | `all_call_sites_discharge` |
| the local-definition half | `positivity_local.rs` | `every_written_value` |

| Field | Written by | Proves | Read by | If the proof fails |
|---|---|---|---|---|
| `(κ0, Field(cap), -1)` edge in the class invariant | `positivity.rs` | `cap >= 1` at every method entry and exit | the invariant consumers ([invariants.md](invariants.md)) | no floor, so every masked index keeps its check |

It runs inside the `relational` row, as a stage of the class-invariant derivation.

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

- `positivity_discharge.rs` reads the call sites (`all_call_sites_discharge`).
- `hir_analyses/shared/callee_lists.rs` names the bodies holding them
  (`CallerLists`), once per run: a round of the fixpoint reads the callers of the
  rebinding method, never the whole program.
- `positivity.rs` owns the fixpoint and the `>= 1` proof (`expr_ge_one`).
- The constructor is the unconditional base case.

Two questions stand behind "every call site", and each has one answer:

| Question | Who answers |
|---|---|
| Can a walk of this program list every call into the method? | `EnumeratedCalls::complete` |
| Which bodies hold those calls? | `CallerLists::callers_of`, lambdas and other classes included |

A caller the second one missed would pass unrefused, so
`axle_sema/tests/pipeline/relational_positivity_callers.rs` hides a `regrow(0)` in
each place a caller can stand.

Only `cap >= 1` is produced. `mask >= 0` follows from it together with the
verified `mask == cap − 1`.

## A literal argument arrives under a cast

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

## A mask copied into a local counts

`close_masks` expects the AND's operand to be `self.<field>` syntactically. A
container often writes `let m = self.mask; … h & m` instead. Either operand is a
candidate, since `X & M` lies in `[0, M]` for any `X` once `M >= 0`. The copy's
equality edge (`m == self.mask`, seeded by `seed`) carries the floor across. The
same edge is killed by a rebind of the field, so a stale alias severs the chain
rather than outliving it. Without the alias, the masked access keeps its check.

## A factor decided in a local counts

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

## The enabling contract — every incoming edge is a listed one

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

## Reading what the engine decided — `AXLE_REL_TRACE=1`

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

## Limits / Uncabled

| Item | State | Where it would plug in |
|---|---|---|
| A factor decided across more than one local binding | not proven: the search is bounded to one hop | `container/positivity.rs`, `MAX_LOCAL_HOPS` |

## See also

- [`invariants.md`](invariants.md) — the class-invariant engine this tier extends with argument preconditions, and the trace that reports it
- [`arraylist-size-cap.md`](arraylist-size-cap.md) — the `len <= cap` tier whose grow transfer needs this floor
- [`dataflow.md`](dataflow.md) — the CFG and transfer the fixpoint runs on

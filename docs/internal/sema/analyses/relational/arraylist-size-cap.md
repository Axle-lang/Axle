# The `ArrayList` `size <= cap` tier

**What.** The relation `len <= cap` of a growing `ArrayList`, verified across its methods and spent by its `data[self.len]` accesses.

**Why.** A pure difference-bound domain cannot close it, because the grow doubles `cap` by a multiplication whose change is a variable.

**How.** A grow transfer validated across methods, plus a precondition discharge for the capacity-setting helper.

| In the code | File (under `bounds/relational/`) | Entry point |
|---|---|---|
| grow transfer | `container/grow.rs` | `grow_edges` |
| `len <= newCap` discharge | `container/grow_precondition.rs` | `precondition_edges` |
| widening candidate | `invariant/invariant_solve.rs` | `field_edges` |
| shared write walk | `container/field_write.rs` | `for_each_self_field_write`, `SelfFieldWrites` |

| Question | Section |
|---|---|
| Why is `data[self.len]` still checked? | [where the tier stops](#where-the-tier-stops-the-constructor-decides) |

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
`axle_hir/src/expr/places/writes.rs`. It applies through `self`, through a proven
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

   `field_edges` (`invariant/invariant_solve.rs`) emits the candidate only when the tight slack is within `WIDENABLE_STRICT_SLACK_MAX`.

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

   **Soundness gate:** source code cannot reassign a parameter (E0004), but the gate reads the HIR, where a term can still be written. Both guarded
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

## Where the tier stops: the constructor decides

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
| Public grow helper whose callers cannot be listed | the precondition is not assumed: the guard is kept, never elided wrongly | `container/grow_precondition.rs`, private-helper gate |

## See also

- [`invariants.md`](invariants.md) — the class-invariant engine whose verifier this tier runs inside
- [`positivity.md`](positivity.md) — the `cap >= 1` floor the grow transfer depends on

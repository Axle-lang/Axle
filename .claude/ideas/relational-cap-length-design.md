# T4.2 — Architecture: elide `ArrayList.add`'s store bounds check via the class invariant `cap ≤ length(data)`

> **Status**: @architect design (design-only, no code). Follow-up to the seed
> cadrage `relational-invariant-bounds-elision.md`.
> **Origin**: perf-sprint master plan TIER 4, T4.2. ROI ~3-5%, off the hot path.
> **Verdict (short)**: architecturally sound and fully specified below; **LOW
> priority GO** — the sound rule set is larger than the seed doc admits (three
> coupled class invariants, not one), and the gain is small. Implement only for
> the compiler-purity principle, strictly gated. See §9.

---

## 1. Problem restatement

The append store in `ArrayList.add`

```
fn add(mut self, value : T) : bool {
    if (self.len >= self.cap) { self.__growTo(self.cap * 2); }
    self.data[self.len] = value;     // ← this store
    self.len = self.len + 1;
    return true;
}
```

lowers `self.data[self.len] = value` to a `HirLValue::Index { receiver:
self.data, idx: self.len, idx_signedness, check }`. `self.data` is a dynamic
array (`T[]`, `ArraySize::Dynamic`); `self.len` / `self.cap` are `i64` fields.

At lowering, `bounds::check_index_access` (`hir_builder/bounds/mod.rs`) computes
`check`. Both the receiver (`self.data`, a `Field`) and the index (`self.len`, a
`Field`) are field places, so `len_key_of` → `None` and `proves_len_bound` →
`false` (it requires `idx` to be a bare `Local`). The interval branch then sees
an unranged field index → **`check = BoundsCheckPolicy::Checked`** (the
default).

Codegen reads that field verbatim (`mem/index/gep.rs`): for a `Checked` dynamic
receiver it emits

```
%len = load i64, ptr (%buf - 8)          ; load_dynamic_array_len
%oob = icmp uge i64 %idx, %len
br i1 %oob, label %trap, label %ok        ; trap → axle_panic_oob
```

That is the redundant guard T4.2 targets. The grow guard immediately above
already guarantees `self.len < self.cap`, and the class invariant
`self.cap ≤ length(self.data)` closes the chain:

```
self.len < self.cap            (grow guard post-condition)
self.cap ≤ length(self.data)   (class invariant — relation between TWO fields)
⟹ self.len < length(self.data) ⟹ store in bounds ⟹ guard elidable
```

`cap ≤ length(data)` is a **relation between two fields** — an interval domain
cannot express it (seed doc §1). This design proves it as a syntactic class
invariant, not with a general relational domain.

---

## 2. sema/codegen boundary (the founding contract)

| Fact | Who | Where |
|---|---|---|
| `check = Elided` on the `add` store's `HirLValue::Index` | **sema** (new analysis) | `hir_analyses::cap_length_elision` |
| drop the `load_len` + `icmp` + trap; emit the bare GEP | **codegen** (unchanged) | `mem/index/gep.rs` reads `check` |

Codegen already reads `check` and skips the guard for `Elided` on a dynamic
receiver (the `if matches!(check, Checked)` block in `compute_index_gep`). **No
codegen change.** This is CONV-001 by construction: sema decides, codegen reads
the field.

The `setUnchecked` shortcut is **rejected** (seed doc §7): it would replace the
direct index store with an FFI call and drop the `ContainerMove::Consumes`
stamp — see §7 below. The only sound route is the compiler-side elision that
keeps the direct store and flips only `check`.

---

## 3. HIR shape — nothing new

- **No new HIR variant, no new field.** The stamp target already exists:
  `HirLValue::Index.check : BoundsCheckPolicy` (mirror of `HirIndexExpr.check`).
  `BoundsCheckPolicy::{Checked (default), Elided}` is the exact enum
  `bounds_dom` / `range` already flip.
- **No serialized side table.** The class invariant (§4) is re-derived per run
  from the monomorphised class in the HIR; it never crosses the
  `stdlib_meta.bin` boundary, so no `#[serde(default)]` risk.
- Transient in-pass structure only: `CapacityInvariant` = a
  `HashMap<TypeId, PairedFields>` where
  `PairedFields { data: u32, cap: u32, len: u32 }` (field layout indices).

---

## 4. Placement in the sema pipeline

New read-mostly analysis `hir_analyses::cap_length_elision`, registered in
`hir_analyses/schedule.rs` **immediately after `bounds_dom`**:

```
… index_signedness → div_guard → range → bounds_dom → cap_length_elision → …
```

`requires()`:
- runs after `range` / `bounds_dom` so it only ever upgrades a still-`Checked`
  access (monotone), exactly like those two;
- runs after monomorphisation (`stdlib_class::instantiate`) so `ArrayList<T>`'s
  `add` body is concrete and `T[]` is a resolved dynamic array;
- **no `AnalysesRun` bit** — an un-run pass keeps `Checked`, which can only lose
  optimisation, never miscompile (the `range` / `div_guard` discipline).

Justification for the position: it must see the same `check` field `range` /
`bounds_dom` left, and it must see the monomorphised class shape. It reads the
whole `HirProgram` (it needs every method of the target class to prove the class
invariant), so it is a whole-program analysis, not a per-function walk.

**Runs on carried collection bodies.** `add` is a `carried_body` method.
Unlike `drop_insertion` / `refcount_balance` / the escape passes — which skip
`carried_body` because they *place cleanup* and would desync it — this pass only
*tightens* `check`. It inserts and removes nothing, so it is safe on carried
bodies (and must run there, since that is where `add` lives). This is an
explicit design requirement: the pass does **not** skip `carried_body`.

---

## 5. Algorithm

Two phases. Both are syntactic / dataflow, no relational fixpoint.

### Phase A — prove the capacity invariant (per class)

For each class `C` in `program.types`, attempt to recognise a
`(data, cap, len)` field triple and prove **three** coupled invariants. All
three are needed for the store proof (§6); the seed doc names only the first.

Let `data` be a field of type `T[]` (dynamic array), `cap`/`len` integer fields.
Scan **every** method of `C` (including `constructor`, `__growTo`, `removeAt`,
`clear`, …) and require:

1. **`length(data) == cap`** — every write to `data` or `cap` matches one of:
   - coupled realloc: `data = malloc<T>(e)` and, with no intervening write to
     `data`/`cap`, `cap = e` (constructor: `e = INITIAL`; `__growTo`: `e =
     newCap`); **or**
   - cap-preserving realloc: `data = malloc<T>(cap)` with no `cap` write
     (`removeAt`), which keeps `length(data) == cap`.
   Any other write to `data` or `cap` → invariant unproven → bail on `C`.

2. **`len ≤ cap`** — every write to `len` matches one of: `len = 0` (constructor
   / `clear`), `len = len + 1` guarded by the append idiom (§B), `len = len - 1`
   (`removeAt`, monotone down). Any other `len` write → bail.

3. **`cap ≥ 1`** — `cap` is only ever set to a literal `≥ 1` (constructor:
   `INITIAL = 8`) or to `cap * k` / `newCap` where the source is provably `≥ 1`
   (doubling of a `≥ 1` value; `reserve` only grows). Any `cap = 0` /
   unprovable → bail.

Additional gates (soundness rails, all mandatory):
- `data` / `cap` / `len` are **private** fields (not writable by external code)
  and their **address is never taken** anywhere (`&self.data`), else an opaque
  channel could break the invariant between guard and store.
- The class has no user-written method that reassigns `data`/`cap`/`len`
  outside the recognised patterns (covered by "any other write → bail").

Record `PairedFields { data, cap, len }` for `C` **only if all three hold**.
Complexity: one linear walk of `C`'s method bodies — `O(size(C))`. Whole pass is
`O(size(program))`.

### Phase B — flip the store's `check`

For each method body of a recognised class `C`, recognise the **guarded-append
idiom** and flip the store:

```
if (self.<len> >= self.<cap>) { self.<G>(...); }   // adjacent statements
self.<data>[self.<len>] = <value>;                 // the store to elide
```

Flip `check → Elided` on the store's `HirLValue::Index` **iff** all hold:

- `<data>`, `<cap>`, `<len>` are the paired fields of `C`, all read off the same
  `self` receiver (`HirExprKind::SelfExpr` / the receiver param), same class.
- The guard statement is **immediately** followed by the store (adjacent in the
  same block); nothing between the guard and the store writes `data`/`cap`/`len`,
  takes their address, or calls any method (the grow call lives *inside* the
  guard body, not in the window).
- The guard is `if (<len> >= <cap>) { G }` (or `<cap> <= <len>`, `<len> == <cap>`
  — the equivalent trigger forms) where `G` is a single call to a method of `C`
  that (a) is covered by Phase A (preserves the capacity invariant) and (b)
  strictly grows: it sets `cap = cap * k` with a literal `k ≥ 2`. With `cap ≥ 1`
  (inv 3) and `len ≤ cap` (inv 2), the trigger `len ≥ cap` forces `len == cap`,
  and `cap' = cap*k ≥ 2·cap > cap == len`, so **`len < cap'`** on the grown
  branch; on the untaken branch `len < cap` already. Either way `len < cap` at
  the store.

Given `len < cap` (guard) and `cap ≤ length(data)` (inv 1) ⟹ `len <
length(data)` ⟹ the store is in bounds ⟹ `Elided` is sound.

**Default-safe / monotone**: anything unrecognised leaves `check = Checked`. The
pass only ever turns `Checked → Elided`, never the reverse (invariant lock, §8).

Complexity: one linear walk per method — `O(size(program))` overall.

---

## 6. Soundness argument (the crux is `len < cap`, not just the invariant)

The seed doc (§0, §5) frames the missing link as the single relation
`cap ≤ length(data)`. That is necessary but **not sufficient**: the store also
needs `len < cap` at the store point, and proving that across the conditional
grow call is the real work.

- `cap ≤ length(data)` (inv 1) is a pure syntactic class invariant — every
  `data`/`cap` write re-establishes it, so it holds at every program point,
  including inside `add` after the grow.
- `len < cap` at the store is the post-condition of the grow guard, and it holds
  **only because** `len ≤ cap` (inv 2) and `cap ≥ 1` (inv 3) together turn the
  trigger `len ≥ cap` into `len == cap` and the doubling into `cap' > len`. Drop
  either inv 2 or inv 3 and the elision is unsound (e.g. a class that lets
  `len > cap` transiently, or a `cap` that can be `0`, could store out of
  bounds after a "grow" that did not actually make room).

The three invariants are jointly the proof obligation. Each is a syntactic
refuse-when-unproven check (seed doc §4: soundness is the theorem you prove per
case, by refusing to conclude). The `add` window has **no intervening call**
between the guard's end and the store, so aliasing / `Shared` / threads (seed
doc §6.1–6.3) cannot slip a reallocation in — the hard cases are structurally
unreachable in the covered pattern.

---

## 7. Why the elision preserves the `compile_fail` (E0501)

`tests/samples/compile_fail/ownership/use_after_add_into_arraylist.axle` expects
E0501: `ArrayList<string>.add(s)` moves `s` into the list, so reading `s` after
is a use-after-move. This depends on `add`'s `value` parameter being stamped
`ContainerMove::Consumes`.

That stamp is produced by
`hir_builder/stdlib_class/instantiate/element_ownership.rs`
(`insert_reclaim_and_mark_moves` / `store_disposition`) **at instantiation**,
which reads the store `self.data[self.len] = value` as a `HirLValue::Index`
whose `value.kind == Param` and `value.ty ∈ {String, HeapOwned<User>}`, and
stamps the parameter `ContainerMove::Consumes`.

This design **does not touch that path**:
- Ordering: `element_ownership` runs during `hir_builder` (instantiation),
  strictly **before** `hir_analyses::cap_length_elision`. The consume stamp is
  already on the parameter before this pass runs.
- Orthogonality: this pass mutates only `HirLValue::Index.check`
  (`Checked → Elided`). It never rewrites the store shape, never introduces a
  `setUnchecked` call, never touches `container_move`. `store_disposition` still
  sees the identical `HirLValue::Index { value: Param, ty: String/HeapOwned }`
  store and stamps `Consumes` exactly as today.

Therefore E0501 still fires. The `setUnchecked` shortcut is the *only* thing
that would have broken it (it turns the direct store into an FFI call, hiding
the `HirLValue::Index` shape the reclaim rewrite keys on), and it is excluded by
construction here.

---

## 8. Test matrix

| Kind | Sample / test | Proves |
|---|---|---|
| compile_pass + **IR guard** | `tests/samples/compile_pass/collections/arraylist_add_elide.axle` — a hot append loop `for … { l.add(i) }`. Guard via `--emit=llvm`: the monomorphised/inlined `add` append path emits **no** `axle_panic_oob` call and **no** `load_dynamic_array_len`+`icmp uge`→trap for the store. | the elision fires and drops the guard |
| compile_fail (existing, must stay red) | `compile_fail/ownership/use_after_add_into_arraylist.axle` (E0501) | the `ContainerMove::Consumes` stamp survived — direct store preserved, no `setUnchecked` |
| compile_pass + **IR guard (negative)** | `compile_pass/collections/cap_invariant_broken.axle` — a hand-written ArrayList-shaped class whose one method sets `cap` without reallocating `data` (breaks inv 1) OR allows `len > cap` (breaks inv 2). Guard: its append store **keeps** `axle_panic_oob` (elision refused). | default-safe: unproven invariant ⇒ guard stays |
| runtime (integration) | the append-loop sample runs to exit 0 and reads back the right values (no OOB, no corruption) | the elision did not miscompile |
| sema invariant | `crates/axle_sema/tests/invariants.rs`: after `cap_length_elision`, no `Elided` was flipped back to `Checked`, and a class without a proven triple has every `add`-store still `Checked` | monotonicity + refuse-when-unproven |

The two IR-text guards (positive: trap gone on the real ArrayList; negative:
trap kept on the broken look-alike) are the anti-drift core — they lock that the
elision fires exactly on the proven shape and nowhere else.

---

## 9. Recommendation — LOW priority GO

- **Gain**: small (~3-5%, off the hot path; the reads were the bottleneck and
  are already elided by the non-negativity / range levers).
- **Cost**: three coupled syntactic class invariants + idiom recognition + a
  whole-program pass that must run on carried bodies. Larger than the seed doc's
  "just prove `cap == length(data)`" framing.
- **Risk**: bounded. Default-safe and monotone (an unproven class keeps every
  guard), the covered window has no intervening call (aliasing/threads
  unreachable), and codegen is unchanged. A bug in Phase A/B can only *fail to
  elide*, unless an invariant check is itself wrong — hence the negative IR
  guard is mandatory.
- **Verdict**: implement **only** if the compiler-pure route is wanted for the
  principle (the seed doc's stance). It is architecturally clean and fully
  specified here. If the sprint is chasing raw wins, defer — the ROI does not
  justify the analysis surface.

### Delta d'arborescence (if built)

```
+ crates/axle_sema/src/hir_analyses/cap_length_elision.rs   (~<450 lines: Phase A + Phase B)
~ crates/axle_sema/src/hir_analyses/mod.rs                  (pub mod)
~ crates/axle_sema/src/hir_analyses/schedule.rs             (register after bounds_dom)
  crates/axle_codegen/…/mem/index/gep.rs                    (UNCHANGED — already reads `check`)
+ tests/samples/compile_pass/collections/arraylist_add_elide.axle
+ tests/samples/compile_pass/collections/cap_invariant_broken.axle
~ .claude/docs/sema/analyses/…                              (document the new stamp, CONV-035)
```

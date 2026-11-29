# Perf runtime — HashMap (SwissTable pure-Axle)

> Last review: 2026-11-29

**Date:** 2026-07-13
**Lens:** perf — probing, load factor, rehash, hash function of the `HashMap<K,V>`

Not a sprint-11 territory: no sprint-11 sheet covers the hash map. The `HashMap<K,V>` is a SwissTable **written in Axle** (`crates/5-stdlib/axle_stdlib/axle/collections/hashmap.axle`), not Rust runtime code: open addressing, SIMD groups of 16 lanes, h2 metabytes, probe `i8x16.eq().movemask()` + `cttz_i32`. The hash dispatches through the compiler builtin `hash_key` (SplitMix64 double-keyed for i32/i64/classes, `hashStringSeeded` for string, 128-bit key from the OS CSPRNG, HashDoS-safe). Read-only; figures `(to confirm)`.

> **Status (checked on 2026-11-29).** The line numbers below are those of the file as it stands now (`put` at `:184`, `__rehashInto` at `:360`, `__locate` at `:568`). The rehash keeps the capacity when the live keys fill at most half of it, so a tombstone-triggered rehash no longer grows the table (`hashmap.axle:223`).

---

## Summary

The algorithmic core is **first class**: SIMD probing by groups of 16, metabyte mirror for wrap-around without overrun, `cttz` to iterate the match mask, 7/8 load factor as in hashbrown, walkable tombstones. This is flat_hash_map / hashbrown level, to be protected. The residual gains lie in the **growth and rehash policy**, not in the probe: the load-factor check runs **before** knowing whether the `put` is an overwrite (premature growth on a rewrite at the threshold, still open), and each new `HashMap` does **3 immediate `malloc`** even if it stays empty (open).

| Severity | Subject |
|---|---|
| S2 | Load-factor tested **before** the probe for an existing key: an overwriting `put` at the threshold forces a useless growth |
| S3 | Eager construction: 3 `malloc` (meta + keys + values) at `new HashMap()`, even for a map that stays empty or holds 1 entry |
| S3 | Rehash recomputes the full `hash_key(key)` per live entry — O(key bytes) for string keys |
| S4 | The probe loop is duplicated almost identically in seven methods |

---

## Findings

### [S2] — `hashmap.axle:184-231` — load factor tested before the probe: an overwrite at the threshold grows the table for nothing

**Problem.** `put` (`hashmap.axle:184`) tests the load factor and rehashes **first** (the block that ends at `:225`), *before* the probe loop starts (`:227` onward), therefore before knowing whether `key` already exists. Yet a `put(existingKey, newValue)` is an **overwrite**: it increases neither `len` nor `occupied`. If the table sits exactly at the 7/8 threshold, a stream of overwrites of keys already present **triggers a growth** each time the test is crossed — although no entry is added. After the growth the threshold is no longer reached, so it is a one-shot per step — but it is an **entirely free** growth: the table grows to receive insertions that will never happen (they are only rewrites). And below `FAST_GROWTH_LIMIT` the free step is ×4, not ×2.

**Why it costs.** A workload "table full at 7/8, repeated rewrite of the same keys" (counters, aggregation `map[k] = f(map[k])`, memoisation that refreshes) pays an O(cap) rehash — allocation of 3 enlarged arrays + reinsertion of all entries — for an operation that should have been a simple in-place store in `values`. The growth is triggered by mere presence at the threshold, regardless of whether the call is an insert or an overwrite.

**Correction.** Probe for an overwrite first, and test/trigger the rehash **only on the real insertion path**. Structurally: move the load-factor block (`:184-225`) after the existing-key match loop, just before claiming a new `claimedSlot`. Subtlety: the probe runs on the current `mask`/`meta`; if the rehash happens in the middle the probe must be redone — so the clean pattern is "probe for an overwrite; if found, store and return; otherwise, if at the threshold, rehash then re-probe for the insertion". A little more code, but it removes any growth on overwrite. A **local Axle** fix, semantics preserved. `(to confirm)`.

**Ref.** `hashmap.axle:184-231` (`put`), `:198-225` (the threshold test and growth before the probe), `:227` (start of the probe).

---

### [S3] — `hashmap.axle:43` constructor — eager construction: 3 mallocs at `new HashMap()`

**Problem.** The constructor allocates three arrays at once — `meta` (32 bytes: 16 + 16 mirror), `keys` (16×sizeof K), `values` (16×sizeof V) — and splats the sentinels in a loop. Every `HashMap` created pays these 3 `malloc` plus the init loop, **even if it stays empty** or receives a single entry.

**Why it costs.** Transient maps and maps-of-maps are a common pattern: `HashMap<string, HashMap<string,i64>>`, a local map per loop iteration, a `group-by` creating a sub-map per key. Each new sub-map = 3 `malloc` + init, often for 0 or 1 entry. hashbrown and abseil delay the allocation: a new table points at a **shared static group** of empty sentinels (no allocation), and allocates only at the first `insert`. Here there is no "empty singleton".

**Correction.** Lazy allocation: `cap = 0`, `meta/keys/values` not allocated (or pointing at a shared static sentinel if the language exposed one); the first `put` does the initial `__rehashInto(16)`. `get`/`containsKey` on a map with `cap == 0` return `null`/`false` immediately without probing. Cost: a `cap == 0` branch at the head of the hot accesses — negligible against 3 `malloc` saved per empty map. A **local Axle** fix. Careful with `clear()` (`hashmap.axle:159`), which walks `cap + 16` bytes writing `ctrlEmpty` without any non-allocation guard — making it consistent with the lazy state is part of the fix. `(to confirm)`.

**Ref.** `hashmap.axle:43` (constructor), `clear` (`:159`, assumes an allocated table).

---

### [S3] — `hashmap.axle:360-405` (`__rehashInto`, `hash_key` at `:397`) — rehash recomputes the full hash per entry

**Problem.** `__rehashInto` recomputes `let h : i64 = hash_key(key)` for **each** live entry re-homed (`hash_key` at `:397`, inside the walk of `__rehashInto`, followed by `__insertRaw(key, value, h)`, `__insertRaw` at `:317`). The metabyte only keeps the 7 bits of h2 (`h2Mask = 0x7F`, encoding documented at the top of the file) — the full 64-bit hash is stored nowhere. A rehash must therefore rehash every surviving key in full.

**Why it costs.** For `i64` / `i32` / class keys, `hash_key` is an inlined SplitMix64 (a few instructions) — negligible. For **string** keys, `hashStringSeeded` is a keyed mix over **all the bytes** of the key: a rehash of a table of M string keys of average length L costs O(M·L). On a string-keyed table that grows by successive doublings up to hundreds of thousands of entries, the cumulative cost of the rehashes rescans all keys log2(N) times.

**Why it is *inherent* (hence S3, not S2).** Keeping only 7 bits of hash in the metabyte is **the** SwissTable choice that gives memory density (1 metabyte per slot instead of 8). Storing the full 64-bit hash per slot to save it at rehash would **destroy** the memory advantage — it is the trade-off of the structure, not a defect. The only realistic mitigant: fewer rehashes (see S2 — removing the free rehashes on overwrites reduces the number of full re-hashes mechanically). Noted for visibility on large string maps.

**Correction.** None direct without breaking the metabyte density. Indirectly benefits from the S2 fix (fewer rehashes = fewer re-hashes). Do not store the full hash. `(to confirm)`.

**Ref.** `hashmap.axle:360-405` (`__rehashInto`, the re-home walk), `:397` (`hash_key` recomputed), the 7 h2 bits kept alone (documented at the top of the file).

---

### [S4] — the probe loop duplicated seven times — and the duplication is a constraint, not an oversight

**Problem.** The SIMD probe loop (load the group, `eq(needle).movemask`, iterate via `cttz`, test the empty mask, advance by `groupWidth`) is copied almost identically in **seven** methods, each re-declaring locally `groupWidth` / `h2Mask` / `ctrlEmpty`:

| method | line (now) | local constants |
|---|---|---|
| `put` | `:184` | `:186-192` (before: 124-241, consts `:126-132`) |
| `__insertRaw` | `:317` | (before: `:253-257`) |
| `containsKey` | `:411` | (before: `:346-348`) |
| `get` | `:454` | (before: `:389-391`) |
| `getOrDefault` | `:502` | (before: `:453-455`) |
| `__locate` | `:568` | (before: `:504-506`) |
| `remove` | `:692` | (before: `:600-605`) |

`__locate` (`@upsert("probe")`, `:567`) belongs to the probe-once upsert family (`__valueAt` `:615`, `__valueAtOr` `:631`, `__setValueAt`) driven by `hir_passes::upsert_idiom` — it is an **added** copy, not a factorisation.

**Why this is only S4, and why factorisation is blocked.** It is **not** a runtime cost: each method is compiled separately and the probe is optimal in each. It is maintenance debt — an improvement to the probe (prefetch, unroll, change of group width) must be applied seven times, and a divergence would introduce a silent bug. But the duplication is today **documented as required** (the comment above `getOrDefault`, at `:503-512`): delegating to a helper would break the "no body" rule of `hir_analyses::ffi_string_ownership` and would leak a key buffer per call.

**Correction.** None while this constraint holds. A helper `__probe(key) : i64` returning the slot or `-1` would be the wanted form; the constraint must first be lifted on the `ffi_string_ownership` side, not on the stdlib side. `(no measurable perf gain)`.

**Ref.** the comment above `getOrDefault` (`:503-512`) giving the reason for the duplication, and the seven sites of the table above.

---

## Synthesis

| Severity | Count | Items |
|---|---|---|
| S2 | 1 | Load-factor before the probe ⇒ growth on overwrite (`hashmap.axle:184-231`) |
| S3 | 2 | 3 eager mallocs at construction; full rehash per live key (`hashmap.axle:360-405`, inherent) |
| S4 | 1 | Probe duplicated seven times (maintenance debt, blocked by `ffi_string_ownership`) |

**Verdict.** The SwissTable algorithm is **excellent and to be protected** (16-lane SIMD probe, anti-overrun metabyte mirror, hashbrown load factor, HashDoS-safe hash keyed from the OS CSPRNG). The remaining real lever is the **growth policy for overwrites** (probe for the overwrite before testing the load factor — removes a free growth on a rewrite at the threshold). It is correctable in pure Axle, without touching sema or codegen, preserves the observable semantics (samples green), and bounds memory to the real working set. Measurement constraint: the growth step goes through a local (`factor`), so any rewrite of the site must be checked on the guard count **at `-O0`** — `-O3` hides a loss of the masked-index elision. The rest (eager construction, full re-hash at rehash) is orientation to be conditioned on a bench. **Fix first: the overwrite growth, once a churn/overwrite bench exhibits it.**

## Limits / Uncabled

| Item | State | Where it would plug in | Ledger |
|---|---|---|---|
| Overwrite probed before the load-factor growth (S2) | Not started | `crates/5-stdlib/axle_stdlib/axle/collections/hashmap.axle` (`put`) | §958 |
| Lazy allocation of an empty `HashMap` (S3) | Not started | the same file (constructor, `clear`, the `cap == 0` branches) | §959 |
| Probe loop shared by a helper (S4) | Not started (blocked: `ffi_string_ownership` forbids bodies that leak a key buffer) | `hir_analyses/memory/ffi_string_ownership/` (the constraint) then `hashmap.axle` | §960 |

# Perf runtime — StringBuilder (append/concat, growth)

> Last review: 2026-11-29

**Date:** 2026-07-13
**Lens:** perf — incremental string construction: reallocation, capacity, copies, allocation churn on append

A **builder** angle, distinct from `sprint-11/PERF_RUNTIME_STRING` (which targeted the native shims of `std/text` — `trim`, `f64ToString`, `toLowerCase` — and the inherited runtime path `axle_string_concat`). Here we look at the `StringBuilder` class written in pure Axle (`crates/5-stdlib/axle_stdlib/axle/text/text.axle`, the class at line 1125 at the time of the check; it was at lines 962-1284 when the sheet was written): its growth geometry, its copies on append, the absence of pre-sizing, and the cost of the typed appends. Read-only; figures `(à confirmer)`. Runtime foundation: `putStr` / `stringFromBytes` (marshalling).

---

## Summary

The `StringBuilder` is **well designed overall**: `append(string)` does a single bounded `putStr` after a single `_reserve` (no per-byte FFI loop, `text.axle`, `append`), `_writeI64` formats integers **in place** without intermediate string nor allocation (`text.axle`, `_writeI64`), `toString` materialises in one allocation plus one copy (`text.axle`, `toString`), and growth doubles the capacity (`text.axle`, `_reserve`). The residual costs are targeted: `appendF64` materialises a complete `AxleString` and then **copies** its content into the buffer, `appendBool` materialises a string literal just to copy 4–5 bytes, and there is **no capacity constructor** — a builder of known final size pays every intermediate doubling.

| Severity | Subject |
|---|---|
| S2 | `appendF64`: `__f64ToString` (1 allocation) **then** a re-copy into the buffer → 1 discarded allocation + 2 copies per appended float |
| S3 | No `withCapacity` constructor: a build of known size undergoes every doubling |
| S3 | `appendBool` materialises `"true"`/`"false"` as an `AxleString` (malloc) to copy only 4–5 bytes |
| S4 | `appendChar`: one `_reserve(1)` (hence one growth test) **per** emitted UTF-8 byte (up to 4 per codepoint) |
| S4 | `toString` reallocates at each call — repeated materialisation of a builder mutated in a loop recopies everything each time |

---

## Findings

### [S2] — `text.axle`, `appendF64` (sheet line 1166-1168; now line 1333-1334) — a throw-away string for a float

**Problem.** `appendF64` delegates to `self.append(__f64ToString(v))`. `__f64ToString` is today **single-allocation**: it formats into a stack buffer, first `F64_STACK_BUF_SHORT` (64 bytes), then `F64_STACK_BUF_LEN` (512 bytes) (`native/text/text.rs:371-375`), via `StackBuf` + `write!` in `display_f64_in` (`:377-397`), and builds the `AxleString` in a single allocation from the filled prefix (`AxleString::build`, `:387-396`) — the two-allocation `AxleString::from_rust(v.to_string())` only survives as an overflow fallback in `__f64ToString` (`:399-411`), never reached for a real `f64`. `append` then takes this `AxleString`, reads its length, calls `_reserve`, and **copies** its bytes into the buffer via `putStr`. Balance: **1 discarded allocation and 2 copies** to append a float — the intermediate string is entirely built, copied, then thrown away.

**Why it costs.** The `StringBuilder` exists precisely to **avoid** intermediate allocations — that is its reason for being, compared with `a + b + c`. `_writeI64` does this exemplarily for integers (direct formatting into the buffer, zero allocation). `appendF64` is the exception that betrays the contract: it creates a complete string object only to copy its bytes and free it. On numeric serialisation (CSV/JSON of floats, logs), this is allocation churn in a tight loop where the builder should absorb the float without touching the heap.

**Correction.** Format the float **directly into the buffer**, as `_writeI64` does. The shortest-round-trip float must stay in the native runtime (reimplementing Grisu/Ryū in Axle would risk diverging from the IEEE round-trip). The clean fix: a native shim `__writeF64Into(bufferAddr, len) : i64` that writes the formatted bytes in place (the `StackBuf` already exists; only the single copy into the supplied buffer is missing), returning the new length — **one** copy, **zero** allocation. No such shim exists today (`git grep __writeF64Into` = 0). Semantics preserved (same IEEE representation). `(à confirmer par bench de sérialisation float)`.

**Ref.** `text.axle`, `appendF64` (`:1333-1334`); the zero-allocation model `_writeI64` (`text.axle`, `_writeI64`); the single-allocation `__f64ToString` at `native/text/text.rs:286,296-311`.

---

### [S3] — `text.axle`, constructor and `_reserve` (sheet line 970-1010; now `_reserve` at line 1161) — no capacity constructor

**Problem.** The only constructor allocates a fixed 16-byte buffer (`new i8[16]`). `_reserve` then doubles the capacity at each overflow (`newcap = newcap * 2`) and **copies the whole buffer** at each step, through a counted `for` that `hir_passes::idioms::array_idioms` lowers to one `memcpy`. The `realloc` fold that the comment beside `_reserve` describes does not reach the shipped stdlib: `branch_outline` moves the growth into the free function `StringBuilder._reserve$tail`, which a stdlib build does not fold (ledger entry 325; `string_builder_grow_keeps_its_copy.axle` pins the explicit copy, `realloc_growth_published.axle` pins the fold on a user program). A builder whose final size is known in advance (for example "I am going to concatenate these N chunks of M bytes") cannot pre-size: it goes through every step 16 → 32 → 64 → … → final.

**Why it costs.** Geometric growth guarantees an **amortised** O(n) copy cost over the whole construction (good) — but the constant factor is doubled compared with a pre-sized buffer: building a string of size S by doubling from 16 goes through about 2·S bytes in total (16+32+…+S), where a `withCapacity(S)` would reallocate none. A `realloc` would remove the copy on glibc (`mremap`); the shipped stdlib keeps the copy, so the constant factor stands.

**Correction.** Expose a constructor `constructor(capacity : i64)` (or a static method `withCapacity`) that allocates `max(16, capacity)` directly, and/or a public method `reserve(extra : i64)` delegating to `_reserve` (underscore-named internal method, `text.axle`, `_reserve`, line 1161). The internal mechanism exists already — it only needs to be exposed. A **local Axle** fix, purely additive, no regression. The pattern is standard (`StringBuilder(cap)`, `Vec::with_capacity`). `(à confirmer)`. `git grep withCapacity -- crates/5-stdlib` = 0 hits at the time of the check.

**Ref.** `text.axle`, constructor (the single 16-byte constructor) and `_reserve` (doubling + copy loop folded into `realloc`).

---

### [S3] — `text.axle`, `appendBool` (sheet line 1175-1178; now line 1342) — a literal is materialised as a string

**Problem.** `appendBool` does `return self.append("true")` / `self.append("false")`. Each literal `"true"`/`"false"` is an `AxleString` — hence a `malloc` (8-byte header + bytes + NUL, cf. the sprint-11 STRING [P3] on the absence of SSO) — that `append` reads and then copies into the buffer (memcpy) before freeing it. Two throw-away allocations to append 4 or 5 constant bytes.

**Why it costs.** As with `appendF64`, this violates the contract "the builder allocates no intermediate". `appendBool` is frequent in serialisation (JSON booleans, flags). The bytes are **constant and known at compile time** — pushing them directly into the buffer requires no string.

**Correction.** Write the constant bytes directly, without materialising a string: a small loop of `_pushByte` over the 4/5 bytes, or better a `_reserve(5)` plus direct stores `self.data[self.len+i] = …`. Zero allocation. A **local Axle** fix, trivial, identical semantics. (Depending on the availability of a helper "append literal bytes"; failing that, the `_pushByte` loop suffices and stays allocation-free.) `(à confirmer)`.

**Ref.** `text.axle`, `appendBool` (`:1342`); the contrast with `_writeI64` / `appendChar`, which push bytes without a string.

---

### [S4] — `text.axle`, `appendChar` (sheet line 1054-1076, now `:1221`) and `_pushByte` (sheet 1017-1021) — one `_reserve` per UTF-8 byte

`appendChar` encodes a codepoint into UTF-8 by pushing its bytes one by one through `_pushByte`, and each `_pushByte` calls `_reserve(1)`. A 4-byte codepoint therefore triggers **4** `_reserve` calls — 4 tests `need <= cap` — where a single `_reserve(4)` at the start would suffice.

**Why this is only S4.** The overhead is a handful of well-predicted branches per codepoint, with no allocation (the `_reserve` reallocates only on a real overflow). Negligible except in a very tight UTF-8 encoding loop over multi-byte text (CJK, emoji). To note for tidiness.

**Correction.** Reserve once at the start of `appendChar`, according to the width computed (1–4 bytes, known after the range branch), then store directly without re-testing the capacity per byte. A **local Axle** fix, marginal. `(à confirmer)`.

**Ref.** `text.axle`, `appendChar` (`:1221`), `_pushByte` → `_reserve(1)`.

---

### [S4] — `text.axle`, `toString` (sheet line 1217-1221) — reallocates at each call

**Problem.** `toString` does `bytesToString(self.data, self.len)` (`text.axle`, `toString`, line 1385) — one allocation plus one copy of the current content, leaving the builder intact (documented in the comment beside it; `clear()` keeps the capacity). Correct for a one-off materialisation. But a "mutate then materialise in a loop" pattern (`for … { sb.append(x); result = sb.toString(); }`) recopies **the whole buffer** at each turn — O(n²) in the final size if `toString` is inside the loop.

**Why this is only S4.** It is a **usage** trap, not a defect of the builder: `toString` *must* copy (the returned string is independent and owned; the builder remains mutable). The O(n²) cost comes from calling `toString` in an accumulation loop, not from the implementation. To be reported as a usage note / documentation rather than a code fix.

**Correction.** None on the implementation side (single allocation + single copy is optimal for the intended semantics). Direction: document calling `toString` **once** after the append loop; possibly a `toStringConsuming()` that transfers ownership of the buffer without a copy when the builder is no longer reused (to be evaluated — it requires giving up `data` instead of copying it). `(sans action code immédiate)`.

**Ref.** `text.axle`, `toString` (single allocation + copy, builder preserved).

---

## Synthesis

| Severity | Count | Items |
|---|---|---|
| S2 | 1 | `appendF64` = 1 throw-away string + 2 copies per float (`text.axle`, `appendF64`) |
| S3 | 2 | No public `withCapacity`/`reserve` (`text.axle`, constructor and `_reserve`); `appendBool` materialises a literal (`text.axle`, `appendBool`) |
| S4 | 2 | `_reserve` per byte in `appendChar` (`text.axle`, `appendChar`); `toString` recopies at each call (usage trap, `text.axle`, `toString`) |

**Verdict.** The `StringBuilder` respects its contract for the main hot paths: `append(string)` as one bounded `memmove`, `_writeI64` as direct zero-allocation formatting, `toString` as a single allocation. The two fixes with real impact can be corrected **in pure Axle / stdlib**: (1) **`appendF64`** must format the float in place through a native shim `__writeF64Into` — `__f64ToString` already follows the single-allocation pattern (stack buffer + `from_bytes`), so what remains is the throw-away string itself, built only to be copied and freed, which betrays the builder's reason for being; (2) **expose a capacity constructor** (a public `withCapacity`/`reserve` — the internal mechanism already exists) removes the doubling copies for builds of known size. `appendBool` (literal materialisation) is a trivial fix of the same kind. The rest is marginal or a usage matter. No change touches an observable result — samples green. **Fix first: `appendF64` and the capacity constructor.**

## Limits / Uncabled

| Item | State | Where it would plug in | Ledger |
|---|---|---|---|
| `appendF64` formats in place through `__writeF64Into` (no throw-away string) | Not started | `crates/5-stdlib/axle_stdlib/axle/text/text.axle` (`appendF64`), a native shim beside `native/text/text.rs` | §957 |
| Capacity constructor and public `reserve` | Not started | `text.axle` (`StringBuilder` constructor, `_reserve`) | §957 |
| `appendBool` without a literal string | Not started | `text.axle` (`appendBool`) | §957 |
| One `_reserve` per codepoint in `appendChar` | Not started | `text.axle` (`appendChar`) | §957 |

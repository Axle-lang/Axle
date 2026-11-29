# 04 — Verbosity, redundancy, over-design, and breakage

> Last review: 2026-11-29

Everything below is **already in the language** — so this is not a list of gaps, it is a list of costs that do not buy what they are worth.

Four sections, by felt gravity: the **breakage** (the language betrays its user), the **annotations** (an internal mechanism that leaked into the surface), the **redundancies** (two spellings for one concept), and the **bets** (defensible choices whose price must be known).

---

## Breakage of renamings

This is the only point of this review where the language **breaks its user**, and it cost the showcase library.

The `CHANGELOG` documents, three days apart:

**0.16.0 — two handle types become one.**
> *« A call to an `async fn` and a `spawn` used to mint two distinct handle
> types — a `Future<T>` for the first and a `Task<T>` for the second, each with
> its own verb and its own rules. (…) **`Future<T>` is the surviving name**, and
> `Task<T>` is gone. (…) **`.join()` is no longer a task verb.** »*

**0.17.0 — `let` becomes immutable.**
> *« `let x = 0; x = 1;` compiled; it is now **E0004** (…) Write `let mut x = 0;`
> for a binding the body reassigns. »*

**Consequence.** The sub-module of smalt present in this repository (`tests/programs/smalt`) is a tree from before the migration: `let running = true; … running = false;` in the quick-start of the README and in `examples/spinning_cube/src/main.axle`, `Task<i32>` + `.join()` in the task pool, local `const`s. On this tree, 0.17.0 makes the library fail in almost every file. The migration exists in smalt's history (a commit `refactor(lang)!: let mut for the bindings these programs write`), but some sites were **forgotten** — `let running` is one of them — and nothing signals a sub-module that is behind.

What this changes for the argument: **the cost is real but it is mechanical.** It is not a rewrite, it is a pass (`let` → `let mut` on the reassigned bindings, `Task<T>` → `Future<T>`, `.join()` → `await`) — exactly what an `axle migrate` command would do in one diff. What remains is that **no tool did it: it was done by hand, and sites were missed.**

There is nothing to object to in *each* of the two decisions. The `Task`/`Future` merge is **the right one** (one handle, one verb, the backing read at run time — it is simpler than what JS does with `Promise` vs `Worker`). Immutable `let` by default is **the right one** too (it feeds the scope analysis, which exists only on immutable bindings).

What is at stake is not the right to break — it is **the rhythm against the resynchronisation delay**. Two breaks in three days, while a library of tens of thousands of lines is being written against the language: even when each break is good and the migration mechanical, the user spends days following the compiler instead of writing code — and forgets a site.

**Proposal, by order of efficiency:**

1. **A freeze period** before documenting a "v1". The project's memory already carries "v1 = quality level v1.0.0" — the review proposes adding *frozen surface* to it.
2. **A compatibility mode or a migration pass** for the purely superficial breaks. `Task<T>` → `Future<T>` and `t.join()` → `await t` are **mechanical**: an `axle migrate --from 0.14` does them in one diff, and the cost of the break drops to zero.
3. **A dated deprecation warning, in the compiler**, before each break of this family: a version that still compiles the old form while emitting a warning.
4. The repository's rule for the CHANGELOG is already good (a **Breaking** entry with the migration, an **Added** entry, the README badge in the same commit). What is missing is not the document, it is **the delay**.

---

## `@upsert` — an annotation for a probe

This is the only place where the review frankly says « it is over-designed », and it is interesting because the mechanism behind it is good.

The problem: an idiom optimisation (merge `getOrDefault` + `put` into one hash-table probe) required the **container to declare five roles** in its public surface:

```axle
@upsert("probe")      fn find(self, key : K) : i64
@upsert("slot_read")  fn at(self, slot : i64, fallback : V) : V
@upsert("slot_write") fn store(mut self, slot : i64, value : V) : void
@upsert("lookup")     fn read(self, key : K, fallback : V) : V
@upsert("insert")     fn write(mut self, key : K, value : V) : void
```

What it costs:

- **Five public API entries** to win **one** probe on **one** idiom. The methods are `__`-prefixed, so at least they do not pollute completion — but they are visible in the module's doc, explained in fifteen lines, with a table of what is proved and what is "on the author's word".
- **Half of the annotation is an unverified promise.** The table of `resources-and-annotations.md` is explicit:

  | Claim | Who holds it |
  |---|---|
  | `slot_read`/`slot_write` do not move the geometry | **proved** |
  | the signatures are those the rewrite expects | **proved** |
  | `probe` names the slot that `lookup` would have read | **the author**, unverified |
  | `lookup`/`probe` do not mutate anything observable | **the author**, unverified |
  | `slot_write` writes an **occupied** slot | **the author**, unverified |

- **Only `HashMap` benefits.** No user container is mentioned as having adopted it.
- **The gain is an `_` in the user's code**: `m.getOrDefault(k,0)` + `m.put(k, c+1)` is written **exactly the same** with or without it. It is a performance gain, not an ergonomic one — so the annotation should not exist in the language's surface.

**Verdict: it is an internal mechanism that leaked.** Three outcomes, by order of preference:

1. **Recognise the idiom by shape** (as the reallocation idiom does, which "folds" `alloc; copy; free; publish` into a `realloc` without annotation). The compiler already recognises idioms; this one would be `getOrDefault` followed by `put` on the same container and the same key — which the rewrite already does as an **entry test**. There is no reason for the container to *declare* what the compiler *detects*.
2. If recognition by shape is impossible, **take the annotation out of the user surface** (reserve it for the stdlib, as `@wait` is, which is refused in a program with E0011).
3. Keep it, but **remove the three unverified claims from the public contract** — if they are not verified, they are not contracts, and presenting them as such in the doc is the real defect.

---

## Redundancies

### `Console::println(…)` and `println(…)`

The same builtin, two spellings. The `axle new` scaffold writes the long one, `hello.md` recommends the short one, and the doc of `Console` must explain why the class exists (the surface convention does not justify it — "the one entry the convention does not justify"). **Verdict: keep `println` alone**, or give `Console` members that the builtin does not have (for example `Console::read`, `Console::readLine`, a terminal width). A class that only duplicates a prelude word teaches the reader there are two things where there is one.

### `const` and `let` at file level

Synonyms, admitted as such (« The two spellings are synonyms *there* and nowhere else »). See [`02`](LANGUAGE_REVIEW_02_NOMENCLATURE_2026-10-14.md). **Verdict: remove the old one.**

### The `use` that is a symbol **or** a module

`use std::io;` (module) and `use std::io::File;` (symbol) have the same syntax, and the reader cannot tell which without the list of the library's modules. It is a grammar economy paid for in readability, and the concept index needs **two entries** to explain it. **Verdict: adjust**, at least at the level of the tour: the rule « import the module for its free functions, the symbol for a type » is already the right doctrine, it should be *the* syntax (`use module std::text;` / `use type ArrayList;`) instead of being a convention.

### `!` total non-silence: the bet

This is **not** a redundancy, but it is a bet whose price deserves to be stated. Non-silence covers **all** families, `RuntimeException` and `Error` included, without exemption. In smalt, this bet costs **12 `! E` signatures** — so little, because the code hardly throws. But the stdlib is subject to it too, and two consequences are already visible:

- `ArrayList.removeAt` / `argAt` throw a **bug error** (`IndexOutOfBounds`), so each call site requires a `try` or a declaration. It is the most frequent tax of the language, and it applies to a case that never happens in a correct program.
- A function that adds *one* call to `s.toI32()` gains `! ParseException` in its signature, which propagates to all its callers. The graph of `!` follows the call graph: a string conversion three levels down makes the error carried by seven signatures.

**Verdict: keep the model, loosen the list.** The proposal is in [`02`](LANGUAGE_REVIEW_02_NOMENCLATURE_2026-10-14.md): allow the « close-to-bug » families (`IndexOutOfBoundsException`, `ArithmeticException`, `NullPointerException`, `ClassCastException`) to require no declaration, keeping the obligation for *condition* errors (IO, parsing, timeout, user exceptions). It is exactly the Java distinction, but placed on the **error type** and not on the **class of origin** — simpler and more predictable.

---

## The cleanup mechanisms, and their density

There are **five** that partly overlap:

| Mechanism | What it releases | Who writes it |
|---|---|---|
| synthesised destructor | the owned fields | the compiler |
| `drop()` | what the class adds | the author |
| `defer` | any instruction, at block exit | the author |
| `try (r : T = init)` | the call to `r.close()`, at each exit | the author |
| `Closeable` + E0511 | **forces** one of the three previous ones | the compiler |

Each is justified separately, and the order of execution between them is **specified** (it is rare and good). But it is five things to learn to « release something », and `E0511` is **a constraint**, not a service: a `Closeable` local that reaches the end of its scope without `close()` is a compilation error, even when the intention was legitimate.

---

## The annotations

`@derive`, `@link`, `@layout`, `@upsert`, `@float`, `@inline`, `@heat`, `@target`, `@vectorize`, `@unroll` (plus `@wait`, reserved for the stdlib).

| Annotation | Who should write it | Verdict |
|---|---|---|
| `@derive(Eq, Ord, …)` | everyone | **keep**, it is the best of the ten |
| `@link(symbol = "…")` | whoever touches C | keep |
| `@layout(packed)` | whoever touches C | keep |
| `@target(os = …)` | whoever touches C, **and** the stdlib | keep |
| `@vectorize` / `@unroll` / `@float(fast)` | whoever optimises | keep, but **three performance annotations** for a surface that already has auto-vectorisation: the default should suffice in 95 % of cases, and it does not (otherwise they would not exist) |
| `@inline(always/never)` | whoever optimises | keep, it is the lever of last resort |
| `@heat(cold)` | rarely | keep (but `@inline(always)` + `@heat(cold)` combined is E0001 — a constraint to remember) |
| `@upsert("…")` | **nobody** except the stdlib | see above |

**The density problem is not the number, it is discoverability**: nothing in the language tells a developer *when* to reach for `@vectorize`. The tour presents them at the end of the page under "Performance hints", which is the right place. **Verdict: keep the set, but write for each one what happens if it is not written** — it is the only information that allows deciding.

---

## The visibility default, quantified

Already argued in [`01`](LANGUAGE_REVIEW_01_SYNTAXE_2026-10-14.md#declarations-and-visibility). Summary:

| | |
|---|---|
| visibility markers (smalt) | **1,544** |
| of which explicit restrictions | **586** (491 `pub(crate)` + 95 `pub(file)`) |
| that is | **one explicit restriction every 36 lines** |

It is the only item of this section that touches *every* file of a real project. The language's reasoning (the default follows the form of the declaration: `class` → the class, `struct` → the file) is **good**; what must be revisited is the default rung of a `class`, because in practice the unit of work is the file.

---

## The bet to know (which is not a defect)

One defensible choice whose price is real, listed for the record:

1. **No vtable.** A method that redefines its base's is resolved at the **static** type of the receiver. Polymorphism goes through `trait` (RTTI) or through `is` + narrowing. It is consistent with performance, but a Kotlin/TS developer will write `class Chien : Animal` + `override` and **will have no signal** that it does not dispatch dynamically. The only current remedy is to read the doc. See [`01`](LANGUAGE_REVIEW_01_SYNTAXE_2026-10-14.md#classes-and-inheritance).

## Limits / Uncabled

| Item | State | Where it would plug in | Ledger |
|---|---|---|---|
| Breaking-change policy: freeze, dated deprecation warning, migration pass (`axle migrate`) | Not started | release process and the compiler warnings | §499 |
| Sub-module `smalt` migrated to the 0.16 / 0.17 surface (`let mut`, `Future<T>`, `await`) | Not finished | `tests/programs/smalt` (sub-module) | §255 |
| `@upsert` out of the public surface, or recognised by shape | Not started | annotation surface; the idiom pass | §298 |
| Close-to-bug error families without declaration (`IndexOutOfBoundsException` and the others) | Not started | exception checking | §301 |
| Visibility default of a `class` member (file-level open, as for `struct` members) | Not started | visibility rules | §472 (I-08) |
| `use` module versus symbol: explicit syntax | Not started | `use` declarations (parser and resolution) | §991 |
| `Console::println` duplicate of the prelude `println` | Not started | prelude and the `Console` declaration | §992 |
| Annotation pages: default behaviour without each performance annotation | Not started | the docs of the annotations | §993 |
| `const` / `let` at file level: remove the old spelling | Not started | see [`02`](LANGUAGE_REVIEW_02_NOMENCLATURE_2026-10-14.md) | §995 |
| No vtable: an override is silently resolved statically | Not started | override check on a base-typed receiver | §981 |

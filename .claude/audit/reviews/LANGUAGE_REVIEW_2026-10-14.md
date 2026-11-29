# Axle language review — what remains to be done

> Last review: 2026-11-29

Review done **from the point of view of the developer who writes Axle every day**. The trigger is [smalt](https://github.com/Axle-lang/smalt) — an Axle library (three OS backends, a software rasterizer, `extern "C"` declarations, `unsafe` blocks, written without bindings) — but the subject of the review is **the language**. The criterion, set by the author: *"as pleasant as writing TS"*, with lower-level code where it is needed, and the very-low-level confined to `unsafe`.

This file keeps only what remains to be done. What the code delivered, what the author refused and what was wrong has been removed (`git log`, and [`../decisions/surface-refusals-2026-11.md`](../decisions/surface-refusals-2026-11.md)). Each action points to the ledger entry that carries it.

## Files

| File | Content |
|---|---|
| [`01-syntaxe.md`](LANGUAGE_REVIEW_01_SYNTAXE_2026-10-14.md) | The tour of the syntax: what costs to write, what traps. |
| [`02-nomenclature-et-chemins.md`](LANGUAGE_REVIEW_02_NOMENCLATURE_2026-10-14.md) | Keywords, stdlib names, paths to shorten. |
| [`03-ce-qui-manque.md`](LANGUAGE_REVIEW_03_MANQUES_2026-10-14.md) | What is missing, ranked by daily cost, each with its blocker. |
| [`04-verbosite-et-redondance.md`](LANGUAGE_REVIEW_04_VERBOSITE_2026-10-14.md) | What is over-designed, redundant, or paid for by the user without concerning them. |
| [`06-plan-actions.md`](LANGUAGE_REVIEW_06_PLAN_ACTIONS_2026-10-14.md) | The plan: fixes, workstreams, decisions. |
| [`08-exceptions.md`](LANGUAGE_REVIEW_08_EXCEPTIONS_2026-10-14.md) | The error model: chaining (`cause`) and conversion at propagation. |

## What remains, by benefit / cost

1. **The verbosity of maths.** No operator overloading (`§77`, blocked by `§5.12`): `Vec3` is written `a.plus(b).scaled(2.0)` instead of `(a + b) * 2.0`. It is the biggest gap with the promise of "as pleasant as TS" for a game language.
2. **No value-carrying block** (`§71`): no `if`-expression, nor `unsafe`-expression; the ternary is the only recourse and it does not compose.
3. **The breakage of renamings.** `Task<T>` + `.join()` → `Future<T>` + `await` in 0.16.0, immutable `let` in 0.17.0: two breaks in the same week, and nothing tools the migration (`§499`).

### Wave A — fixes, no workstream

| Action | Entry |
|---|---|
| Make `of` and `drop` contextual | `§252`, `§281` |
| A runtime `assert` and an abort primitive outside `ffi/` | `§497` |

### Wave B — comfort levers

| Action | Entry |
|---|---|
| Operator overloading, **after** ambiguity detection | `§5.12`, `§77` |
| Value-carrying block → `if`-expression, `unsafe`-expression | `§71`, `§869` |
| Tuple and float patterns in `match` | `§112` |
| `Thread` in the prelude | `§300` |
| `Exception.cause` and conversion at propagation | `§257` |

### Wave C — design decisions

| Subject | Entry |
|---|---|
| A parameter is reassignable, a `let` is not | [`06`](LANGUAGE_REVIEW_06_PLAN_ACTIONS_2026-10-14.md) C1 |
| `drop()` names the destructor, and `drop x;` releases: the same word for two acts | `§297` |
| Polymorphism on `class`: no vtable, so a signal at least | [`06`](LANGUAGE_REVIEW_06_PLAN_ACTIONS_2026-10-14.md) C5 |
| Lambda captures: scalars and `Shared<T>`, nothing else | `§3.5` |
| Breaking-change policy before writing the "v1" doc | `§499` |
| `@upsert`: an internal mechanism that leaked into the public surface | `§298` |
| "Close-to-bug" error families, not verified | `§301` |

## Limits / Uncabled

| Item | State | Where it would plug in | Ledger |
|---|---|---|---|
| Operator overloading (after the ambiguity check) | Not started | sema operator typing | `§77` (blocked by `§5.12`) |
| Value-carrying block: `if`-expression, `unsafe`-expression | Not started | parser expression forms, then AST / HIR | `§71`, `§869` |
| Tuple and float patterns in `match` | Not started | `axle_hir` pattern model (only int, bool, char and string literals today) | `§112` |
| `Thread` in the prelude | Not started | prelude policy | `§300` |
| `Exception.cause` and conversion at propagation | Not started | `axle_stdlib` `lang` exception classes | `§257` |
| Make `of` and `drop` contextual | Not started | lexer keywords | `§252`, `§281` |
| Runtime `assert` and abort primitive outside `ffi/` | Not started | runtime and stdlib | `§497` |
| Breaking-change policy and migration tooling | Not started | release process | `§499` |
| `drop()` versus `drop x;` (one word, two acts) | Not started | design decision | `§297` |
| `@upsert` leaked into the public surface | Not started | annotation surface | `§298` |
| Close-to-bug error families | Not started | design decision | `§301` |
| Lambda captures (scalars and `Shared<T>` only) | Not started | lambda capture model | `§3.5` |
| Parameter reassignability | Not started | design decision (see 06 C1) | none, see [`06`](LANGUAGE_REVIEW_06_PLAN_ACTIONS_2026-10-14.md) |
| Polymorphism on `class` without a vtable | Not started | design decision (see 06 C5) | none, see [`06`](LANGUAGE_REVIEW_06_PLAN_ACTIONS_2026-10-14.md) |

# 06 — Action plan

> Last review: 2026-11-29

What remains to be done of the 14 October review, after replay on the binary of 7 November 2026. Each action points to the ledger entry that carries it: that is where it is followed.

Three waves, separated by what they cost **and** by what they commit to. Wave A touches **no** semantics, wave B changes what the compiler accepts, wave C changes what the language **is** and is settled before it is coded.

---

## Wave A — fixes, no workstream

### A3. A runtime `assert` and an abort primitive outside `ffi/` — `§497`

`std::ffi::runtime::panicMsg` is a raw `extern "C" fn`, and it is the **only** means of aborting hard. Proposal: `std::sys::panic(msg)` (or `fail`), and an `assert(cond, msg)` on top of it. Rename `std::core::checks` (`requireTrue`, `checkState`, `fail`, …) to something that says *when* to call it, and make `requireTrue` the primitive that the seven others specialise. No `static_assert` either (`§73`), although `sizeof` / `offsetof` are already AST nodes and `int_eval` already evaluates integers. A `Never` type (`§472`, I-19) would let the abort hold a value position.

### A4. Make `of` and `drop` contextual — `§252`, `§281`

A word reserved only in its context (the header of a `for` for `of`, an operand that follows for `drop`) should not be reserved everywhere. `malloc` and `free` no longer are.

---

## Wave B — comfort levers

### B2. Constant associated with a type — `§292`

Delivered in part: the integer bounds are written `i32.MIN` and `i32.MAX`, for every integer type (CHANGELOG 0.24.0, line 67). Still open: the float constants, and the `math::` helpers that stand in for them. The root cause of an ugly vocabulary: `math::i32Min()`, `math::f64PositiveInfinity()`, `math::f64NotANumber()`. `::` already reaches a static member (`Color::Red`, `Async::sleep`); what is missing is the resolution of a name on a primitive **type**.

### B3. Value-carrying block — `if`, `unsafe` and `match` together — `§71`

Blocker: the *tail-store* transfers ownership, and `drop_insertion` does not have the shape. Take the three together: `unsafe` alone leaves a grammar asymmetry to explain forever.

### B4. Close ambiguity detection, **then** open operator overloading — `§5.12`, `§77`

Overload resolution detects no ambiguity; delivering operator overloading on top of it silently mis-resolves calls. Imposed order: `§5.12`, then `§77`.

### B5. Tuple and float patterns — `§112`

`match (a, b) { (0, 0) => … }` does not parse. Blocker: the coverage rule of a product with labels, which is not local; posing the pattern without the rule would give a `match` that looks exhaustive and falls through to `axle_panic_msg`. The float pattern is a *decision* (which `==` for `-0.0` and `NaN`), to settle before coding; meanwhile fix the message (`NON_LITERAL_EXPR` names the wrong cause).

### B6. Loop labels — `§251`

The best cost/gain ratio of the wave: a field in `StatementKind::Break` / `Continue`, one in the HIR, one LLVM label per labelled loop.

### B7. `std::text`: move out what is not text — `§299`

`csv`, `json`, `encoding`, `escape`, `uuid`, `url`, `version`, `hashing`, `checksum` under a module that means "character string". The mangling is keyed on the *stem*, not on the group: moving a module breaks no symbol and can be done in small pieces.

### B8. `dyn Trait`: finish or remove — `§498`

A clarity marker on top of the same RTTI dispatch. Either the fat pointer is delivered, or it is removed from the user tour and from the concept index.

### B9. The ergonomics proposals — `§302`, `§253`, `§254`

Implicit member `.Variant`, inference from the target (`let l : ArrayList<i32> = new ArrayList();`), collection literals, `using`, `! A | B`, deduplication of `extern "C"`; plus default parameters (`§253`) and automatic module discovery (`§254`).

---

## Wave C — decisions to settle before coding

### C1. A parameter is reassignable, a `let` is not

`fn f(x : i32) { x = 7; }` compiles, whereas `let x = 0; x = 7;` is `E0004`. Two outcomes: make a parameter non-reassignable like a `let` (cost: `args[i] = …` on a parameter becomes illegal), or accept the difference and write it down. `mut` on a `struct` parameter writes through: that is decided, `§474`.

### C3. The error families "close to a bug" — `§301`

`IndexOutOfBoundsException` is checked, so `xs.removeAt(i)` requires a `try` at each call site for an error that cannot happen in a correct program. Proposal: allow `IndexOutOfBoundsException`, `ArithmeticException`, `NullPointerException`, `ClassCastException` to require no declaration, keeping the obligation for *condition* errors (IO, parsing, timeout, user exceptions). A decision, not code: it changes the semantics of every program.

### C4. Closure captures — `§3.5`

Scalar by value or `Shared<T>`, nothing else: a closure cannot capture the object on which it works, and `spawn` accepts no capturing closure. To decide: capture by reference with analysis, capture by `move` with ownership of the captured value, or the documented status quo.

### C5. No vtable — one signal, at least

`class Chien : Animal` with `override` compiles, runs, and calls the **base's** method when the receiver is statically typed as the base, with no signal at all. The minimum remedy is not to add vtables: it is a warning when a method overrides one of a base **and** a receiver of base type receives it. *(Not replayed on the binary: the probe of 7 November was badly written.)*

### C6. Breaking-change policy and migration channel — `§499`

Two breaks in three days (0.16, 0.17). To write: a freeze of the surface, a dated warning before a break, or an `axle migrate --from <version>` pass for the mechanical breaks.

### C7. `@upsert` — take the mechanism out of the surface — `§298`

Recognise the idiom **by shape** (as `realloc_idiom` does for `alloc; copy; free; publish`, with no annotation), or reserve the annotation for the stdlib, as `@wait` is. In every case, remove the three "on the author's word" claims from the public contract.

### C8. Chaining and conversion at propagation — `§257`

`Exception.cause` (wrapping loses the original) and a conversion at propagation (a `! Io` does not narrow to `! App` without a `try` / `catch` per boundary). Detail in [`08`](LANGUAGE_REVIEW_08_EXCEPTIONS_2026-10-14.md).

## Limits / Uncabled

| Item | State | Where it would plug in | Ledger |
|---|---|---|---|
| Abort primitive outside `ffi/`, and `assert` | Not started | `std::ffi::runtime::panicMsg`, `std::core::checks` | §497 |
| `of` and `drop` contextual | Not started | lexer keywords (`crates/1-frontend/axle_lexer/src/keywords.rs`) | §252, §281 |
| Constants on a type: float constants and `math::` helpers (integer bounds delivered as `i32.MIN`) | Not finished | the stdlib `math` module; name resolution of a primitive type under `::` | §292 |
| Value-carrying block (`if`, `unsafe`, `match`) | Not started | expression forms, then `drop_insertion` | §71 |
| Operator overloading, after the ambiguity check | Not started | overload resolution | §5.12, §77 |
| Tuple and float patterns | Not started | match coverage of a product with labels; the float equality decision | §112 |
| Loop labels | Not started | `StatementKind::Break` / `Continue`, HIR, LLVM labels | §251 |
| Non-text modules out of `std::text` | Not started | stdlib module tree | §299 |
| `dyn Trait` fat pointer | Not started | RTTI dispatch | §498 |
| Member `.Variant`, target inference, collection literals, `using`, `! A \| B`, default parameters, module discovery | Not started | parser and sema | §302, §253, §254 |
| Parameter reassignability (decision) | Not started | parameter lowering (`lower_param`) | §474 |
| Error families close to a bug (decision) | Not started | exception checking | §301 |
| Closure captures beyond scalars and `Shared<T>` | Not started | lambda capture | §3.5 |
| Silent base-method call on an override (warning) | Not started | override check on a base-typed receiver | §981 |
| Breaking-change policy and migration channel | Not started | release process | §499 |
| `@upsert` out of the public surface | Not started | annotation surface | §298 |
| Chaining (`cause`) and conversion at propagation | Not started | exception model | §257 |

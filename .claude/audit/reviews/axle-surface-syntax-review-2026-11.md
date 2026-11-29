# Review of the Axle syntax and API surface — gaps, current state, target

> Last review: 2026-11-29

**Date**: 2026-11-05
**Subject**: consistency of the final syntax, developer ergonomics, low-level control, determinism.
**Scope**: the *user* surface (what one writes in a `.axle`), the visible stdlib API, and the ownership/memory rules as they are documented and implemented.
**Sources**: `.claude/audit/reviews/LANGUAGE_REVIEW_2026-11-03.pdf` (26 findings I‑01…I‑26), cross-checked with `docs/src/` (user surface), `.claude/docs/` (internal SSOT), and the code `crates/1-frontend` + `crates/2-sema` where the doc and the parser diverge.
**Short version, by example**: [`axle-api-incoherences-2026-11.md`](axle-api-incoherences-2026-11.md) — 37 cards, each a pair of Axle code snippets (promise vs behaviour).
**Reading rule**: each card gives **Current state** → **Why it is a problem** (a concrete scenario, not a judgement) → **Proposed target** (exact syntax) → **Reflection** (cost, migration, alternatives). The identifiers `M-`, `S-`, `X-`, `L-`, `A-` are stable and referable.

> **Verification of 2026-11-05.** All verifiable claims were confronted with the repository: reading of the parser, of sema, of the formatter, and **execution of control programs** with `target/debug/axle` (0.19.0-dev, f46f889). The probe-by-probe detail is in §10.2; the points that remained documentary are in §10.3. Findings **corrected** after verification: `for…of` **accepts** `: Iterator<T>` (S‑12 corrected); the C-style `for` does not accept `for (let i = …)` (S‑04 specified); the formatter normalises parentheses (S‑04); `throw new` is reported as "redundant", not rejected for another reason (S‑08); `ctor_inline` is a fragility, not an observed divergence (X‑02); the atomicity analysis being "blind to globals" is a **latent hypothesis**, the surface having no mutable global (X‑05). Finding **added**: M‑20 (`let` / `mut self` — requalified as a documentary over-promise after your reply: the code applies a coherent capability model).

---

## 0. Verdict on one page

The base is good: exhaustive `match`, `!` in the return type, opt‑in `| null` with flow narrowing, `defer`, `T | null` vs `T ! E` as two distinct absences, strict separation `::` / `.`, no GC. These are the foundations not to touch (§9).

The problem is not the quantity of features: it is that **the surface tells several different stories for the same notion**. The memory kernel is the worst example — exactly the subject requested:

| Notion | How many vocabularies today | Where |
|---|---|---|
| « this parameter can write » | 2 (`let mut` vs `mut x : T`) + 1 (`mut self`) | `declarations.md:52`, `keywords.md:24` |
| « I pass you ownership » | 2 (`own x : T`, and the silent move of a store) | `transitions.md:215-230` |
| « deterministic cleanup » | 5 (`defer`, `finally`, scope destructor, `drop x`, arena rewind) | `memory.md:477-507`, `error-handling.md:442-487`, `jumps.rs:84-93` |
| « the access failed » | 4 (`get → T \| null`, `set → bool`, `removeAt → throw`, `a[i] → abort`) | `tour.md:1087-1093` |
| « two values are equal » | 5 (`==` converts, `===` same type, `equals()`, `==` on strings by content, `==` on enums by tag) | `tour.md:487-517`, `conventions.md:378-381` |
| « the value is absent » | 2 (user `T \| null`, `Nullable<T>` in the internal doc) | `tour.md:290-307`, `transitions.md:51-56` |

**Structural finding.** Axle chose « the words of use » (`mut`, `own`, `shared`, `new`) rather than types, and inference (tier, refcount, move) where an explicit word would have sufficed. Each of these choices is defensible in isolation; put end to end, they produce rules that **depend on the context rather than on what is written**:

- `mut p : Point` writes the caller on a `class`, a local copy on a `struct`;
- `h.w = mine` moves or copies according to the **type** of `mine`, not according to the syntax;
- `own c : Shared<Cache>` moves nothing: it is a counter increment;
- adding a `spawn` elsewhere in the program makes **all** the refcounts of a class atomic;
- adding a call elsewhere can remove the inc/dec of a `Shared<T>` parameter (`Borrows`/`Consumes` heuristic).

This is what breaks ergonomics and determinism: the developer cannot read a line and know what it does; he must know a global analysis, and this analysis changes when he edits a file unrelated to it.

**Proposed correction plan** (detail §6, roadmap §7): keep the foundations, and apply four rules of cleanliness —

1. **One word = one contract.** No `mut` that means three things, no `own` that does not move, no dead qualifier.
2. **What happens is written where it happens.** The move, the forced tier, the early destruction, the choice of atomicity: a word at the site, not an invisible global inference.
3. **Inference is a default, never an obligation.** `new T(…)` stays automatic; `new heap T(…)` allows locking down when one wants low level.
4. **One need = one channel.** One equality, one error protocol per intention, one cleanup system, one annotation grammar.

---

## 1. Reading grid

Each card is rated on four axes, with a severity:

| Axis | Question | What counts as a defect |
|---|---|---|
| **Consistency** | Do two neighbouring constructions say the same thing? | one notion, several spellings; one word, several meanings; a rule that depends on the type without saying so |
| **Ergonomics** | Can one write the right line without documentation? | surprise at the call site, a diagnostic that does not say what to do, mandatory ceremony |
| **Low-level control** | Can one decide what the machine does? | tier, alignment, destruction, bounds, layout, absence of targeted `unsafe` |
| **Determinism** | Does the same source always produce the same execution? | global analyses, site heuristics, failure policies that differ by tier |

**Severities**: `S1` breaks a correct program or hides a resource (leak/UAF); `S2` daily trap, avoidable but costly; `S3` surface inconsistency, not a bug; `S4` finish.
**Effort**: `S` = days, `M` = weeks, `L` = months.
**Breaking**: `yes` = existing code stops compiling or changes meaning; `no` = additive; `doc` = documentation only.

### Synthesis table

| ID | Finding | Sev. | Effort | Breaking |
|---|---|---|---|---|
| M-07 | The move at a store depends on the type, not on the syntax | S1 | M | yes |
| M-08 | `own self` forbidden on `Shared<T>` although `unshare` exists | S3 | S | no |
| M-13 | No way to force stack/arena/heap: the tier is an invisible global decision | S1 | M | no |
| M-15 | Silent leak of the getter (`return self.field`) documented as design | S2 | M | yes |
| M-16 | `Borrows`/`Consumes` inferred per call site: the performance of a signature depends on its callers | S2 | M | no |
| M-17 | Lambda captures: scalars + `Shared` only, `self` forbidden, nesting forbidden, `async` forbidden | S2 | L | no |
| M-18 | No `Never`; `panicMsg : void`; three non-catchable aborts | S2 | S | no |
| M-19 | Mutable alias not rejected; `mut` is not exclusive | S2 | L | no |
| X-01 | Adding a `spawn` makes all the refcounts of a class atomic, globally | S2 | S | no |
| X-02 | `ctor_inline` changes the recognition of argument moves | S2 | S | no |
| X-03 | `defer` per block, `finally` per construction, destructor per scope, arena dtor at rewind | S2 | M | no |
| X-04 | OOM policy different per tier | S2 | S | no |
| X-05 | `Shared` published by a global: latent hypothesis, unreachable while globals are constants | S3 | S | no |
| X-06 | `refcount_pair_is_net_zero` elision: adding a read changes the emitted ops | S3 | M | no |
| S-01 | `==` converts; `===` same type; 5 regimes; aggregates refused | S1 | M | yes |
| S-04 | Optional parentheses everywhere: `if cond` / `if (cond)`, `match (x)` / `match x`, undocumented C-style `for` | S2 | S | yes |
| S-05 | `:` has seven roles, two spacing conventions | S3 | M | yes |
| S-10 | `const`, struct default, class default: three constant evaluators | S3 | S | no |
| S-11 | `if` is a statement, `match` and `?:` are expressions | S2 | M | no |
| S-13 | No loop labels | S3 | S | no |
| S-14 | Two spellings of a string literal, both interpolating | S3 | S | yes |
| S-15 | Argument labels frozen (no reordering), no default values | S2 | M | partial |
| S-16 | No recursive ADTs (carrying enum payload refused) | S1 | M | extension |
| S-17 | `@derive` limited to non-generic classes | S2 | S | no |
| S-18 | Four error protocols for the same out-of-bounds | S2 | M | yes (stdlib) |
| S-19 | « Value » protocol of the `catch`-expression: last instruction `value;` mandatory | S3 | S | partial |
| S-20 | `panicMsg` without a `Never` type | S2 | S | no |
| S-21 | Three annotation-argument grammars (`@derive(A)`, `@vectorize(width: 4)`, `@link(symbol = "x")`) | S3 | S | no |
| S-22 | `E0001` catch-all: eight diagnostics under one code | S2 | M | no |
| S-23 | Short module names, resolved by global uniqueness | S2 | S | yes |
| S-24 | `type X = Y` is not a transparent alias (own TypeId, struct wrapper) | S2 | S | yes |
| S-25 | `print` / `println` / `Console::print` / `PrintWriter.print`: four levels for one verb | S3 | S | no |
| S-26 | Access: `.length` property for `string`, `size()` method for collections | S3 | S | no |
| S-27 | `char` UTF‑32, `string` UTF‑8, `s.length` in code points, `s.byteLength` in bytes, no iteration over `string` | S2 | M | no |
| S-29 | `@derive(ToString)` + `.toString()`, `@derive(Eq)` + `.equals()` vs `==` | S3 | S | no |
| S-30 | `Thread` outside the prelude while `Future` is in it; `malloc` is a language keyword | S2 | S | yes |
| L-01 | Alignment > 16 not honoured; `@align` absent | S2 | M | no |
| L-02 | `@layout(packed)` exists, but no layout control outside `extern "C"` | S3 | S | no |
| L-03 | Bounds not disableable locally; wrapping arithmetic not selectable | S2 | M | no |
| L-04 | No inline asm, no volatile, no exposed memory barriers | S1 | L | no |
| L-05 | `sizeof`/`offsetof` only near `extern "C"` | S3 | S | no |

> **Method note.** The findings `S-01` to `S-23` overlap the PDF; they are here **verified in the repository** (references in §10) and reformulated with a target. The findings `M-`, `X-`, `L-`, `A-` are new: the PDF audits the site's doc, it does not go down into the memory kernel nor into the parser.

---

## 2. The memory kernel: `mut`, `own`, `borrow`, `Shared`

This is the most critical and most inconsistent zone. The transitions of `Shared` are now written as verbs (`share`, `unshare`, `downgrade`, `upgrade`), manual release as `drop x;`, and dead field qualifiers are refused; what follows is what remains of the crossing of vocabularies:

```
let mut x : T                 // reassignable binding
let mut (a, b) = …            // one mut for several names
fn f(mut p : T)               // mutable borrow (but copy if T is a struct)
fn f(own p : T)               // move
fn m(mut self)                // mutable receiver
fn m(own self)                // consumed receiver (forbidden on Shared, E0504)
share new T(…) / share x      // allocation or conversion to Shared<T>
Shared<T>                     // reference-counted type
unshare s                     // Shared → own | null, consumes the handle
downgrade s / upgrade w       // Shared ↔ Weak
```

The reader must still remember that `own` is a parameter prefix that moves nothing on a `Shared<T>` (M‑03, tracked in the ledger) and that the move at a store depends on the type (M‑07).
### M-07 — The move at a store depends on the type, not on the syntax

**Current state.** `transitions.md:215-230` gives the real rule for a `place = value`:

| Type of the value | Verdict | Effect on the source |
|---|---|---|
| buffer or class object | `Sole` | the store takes the value, the binding is moved |
| `Shared<T>` or `string` | `Retained` | the store co-owns, the binding stays |
| value type owning nothing | `Nothing` | copy, nothing moves |
| value type owning a resource | `Retained` | the copy names the resource, the caller keeps it |

So these three lines have three different semantics without a word distinguishing them:

```axle
h.buf    = mine;      // MOVE: `mine` is consumed, any later read is E0501
h.name   = myString;  // RETENTION: `myString` stays readable
h.point  = myPoint;   // COPY: `myPoint` stays readable
```

And symmetrically, a **read** of a field is never a move:

```axle
let w = h.buf;        // ALIAS: `w` points at the buffer of `h`
                      // if `h` dies before `w`, UAF; if `h` is freed, double free
```

The distinction is a property of the **type** (`Keep::of_stored_type`), not of the site. The developer cannot see, on the line, which of the four applies; he must know the table.

**Verified: execution.** `v1` (`h.w = mine` on an `i32[]`, then `mine[0]`) → **E0501**; `v2` (`h.s = mine` on a `string`, then `mine.length`) → compiles and runs. The same `=`, two contracts. The diagnostic of `v1` moreover says « consumed by an `own` argument » although there is **no `own` argument** in the program: the message describes an internal mechanism, not what the user wrote. (The wording is staged as §983.)

**Why it is a problem.** It is the source of the « field-read alias is not a move » bug documented in the project's memory: one reads `local = obj.field`, the object is destroyed at the end of the iteration, and `local` becomes a dead pointer. The compiler does not refuse it because it does not follow the lifetime of the container. An implicit move is also **not greppable**: finding the ownership transfers in a diff is impossible.

**Proposed target.** **The move is written at the site that performs it.**

```axle
h.buf   = move mine;       // explicit transfer; `mine` becomes invalid
h.name  = myString;        // type rule: co-owned (string)
h.point = myPoint;         // copy

let w = &h.buf;            // an alias is explicit, and its lifetime is tied to `h`
                           // (or refused if it leaves the scope of `h`)
```

- `move` is allowed on any owned value expression: `f(move x)`, `h.w = move x`, `return move x` (redundant but readable).
- Without `move`, a store of an owned value that is not Copy **copies or refuses**; it no longer moves silently. For types that cannot be copied without cost (buffer), the compiler requires `move`.
- A field read produces a **reference** (`&h.buf`) or a copy; never an implicit owned alias.

**Reflection.** It is the most costly change of the list, built on the existing ownership model. An additive version is possible:
1. Accept `move` everywhere (parser + HIR) without changing the current semantics.
2. Emit a warning when a store moves without `move`.
3. Switch the warning to an error at v1.

This leaves time for the samples and the stdlib. The gain is double: readability and greppability (`git grep 'move '` lists all the transfers).

**Effort**: M · **Breaking**: yes (P2) · **Priority**: P1.

---

### M-08 — `own self` forbidden on a `Shared<T>` receiver

**Current state.** `shared-refcount.md:42` and `shared.md:204-206`: an `own self` method on a class called through a `Shared<T>` handle is refused **E0504**, because it would take the object away from all the other handles. That is correct. But the only way to recover unique ownership is `unshare s`, a prefix verb.

```axle
let s = share new Cache();
let u = unshare s;                 // the only door
```

If the class declares `fn consume(own self)`, one cannot call it on `s`; one must first `unshare s`, then `u.consume()` — two steps, the first of which can fail at run time.

**Why it is a problem.** The user sees an `own self` method in the class and thinks it is callable; the compiler refuses it with a dedicated code (E0504), but the message must explain the sequence `unshare` + call. Today the doc says it; the diagnostic says less. (The former name `try_unwrap` of this sequence no longer exists: the verb is `unshare`.)

**Proposed target.** Keep the refusal (it is sound), and **make the hint executable**:

```
E0504 : `consume` takes `own self`, but `c` is a `Shared<Cache>` — another handle may exist.
        hint: `let u = unshare c; if (u != null) { u.consume(); }`
```

**Reflection.** One could also allow `own self` on `Shared<T>` by lowering it to `unshare self`: the method would fail at run time if another handle exists, which is a trap (an `own` that can fail). It is better to keep the compile error and make the path explicit.

**Effort**: S · **Breaking**: no.

---

### M-13 — No way to force stack / arena / heap: the tier is an invisible global decision

**Current state.** The tier is chosen by the escape analysis (`escape-analysis.md:16-71`, `tiers/overview.md:33-65`):

1. `new T(…)` is first `HeapAlloc`;
2. if it does not escape, `StackAlloc`;
3. if it escapes the scope but not the frame, `ArenaAlloc`;
4. otherwise it stays `HeapAlloc`;
5. `share new T(…)` is `SharedAlloc`.

The user can force **nothing**. The concrete consequences:

- **A large local object can be promoted to the stack**, which may exceed the thread's stack for a buffer of several MB: the program crashes at run time, with nothing in the source foreshadowing it.
- **Adding a `return` or a `throw` silently demotes** a stack allocation to the heap: a visible performance change, invisible in the diff.
- **Adding a `spawn`** in an unrelated function makes a class's counter atomic (X-01).
- **No way to audit the tier** in the source code; one must run `axle build --emit=hir` and read the HIR (a line `stack Point(…)` / `new Point(…)`), which is not a normal development practice.
- **No way to say « do not promote »** for an object that must stay on the heap (stable address for the FFI, large buffer, debugging).

**Why it is a problem.** It is the most direct loss of low-level control: the language promises « no GC, deterministic cleanup », but the **location** — which determines the cost, the lifetime and the stability of the address — is entirely delegated to a global analysis. The developer cannot write a line that says « this object goes on the heap », nor a line that says « this object goes in the arena of this request ».

**Proposed target.** **`new` accepts a tier qualifier, exactly as `shared` does today.**

```axle
let auto  = new Point(3, 4);         // inference (current behaviour)
let st    = new stack Point(3, 4);   // forces the stack; error if the object escapes
let ar    = new arena Point(3, 4);   // forces the frame's arena
let hp    = new heap Point(3, 4);    // forces the owned heap, never promoted
```

- A forced tier is **verified**: a `new stack x` returned by the function is a compile error (« a stack-pinned value cannot escape its frame »), not a silent promotion. It is the difference between an annotation and a wish.
- `new heap` guarantees the stable address and the non-promotion — useful for the FFI and for large buffers.
- `new arena` makes explicit the arena that the analysis chooses today; it also allows writing `arena { … }` as a reset scope (see X-03).

And an explicit block for the arena:

```axle
arena {
    let tmp = new arena Buffer(4096);
    process(tmp);
}   // arena reset at block exit, destructors first
```

**Reflection.** The qualifier `new <tier>` is the only extension that stays coherent with the existing `share new`. The alternative — `@stack` / `@heap` annotations on the declaration — is worse: the tier is a property of the **allocation**, not of the binding, and an annotation on the `let` does not say which expression produced it. The word at the site of `new` is the right granularity.

The implementation cost is real but bounded: the HIR already has the four variants (`StackAlloc`, `ArenaAlloc`, `HeapAlloc`, `SharedAlloc`, `tiers/overview.md:22-29`) and the analysis already stamps `AllocEscape`. It is a matter of **short-circuiting the analysis** when a tier is written, and of producing a diagnostic if the analysis contradicts the choice.

**Effort**: M · **Breaking**: no (additive) · **Priority**: P1.

---

### M-15 — The silent leak of the getter is documented as design

**Current state.** `philosophy.md:95-102`:

> « A getter that returns an owned field (`return self.buf;`) is admitted. So a caller can hold a reference into an object it owns. When that reference is returned out of the scope that owns the object, the program is kept safe by **withholding the owner's teardown**, not by refusing it. **The owner then leaks**, whichever way the result is spelled. »

So:

```axle
class Holder {
    buf : i32[];
    fn data(self) : i32[] { return self.buf; }   // admitted
}

fn leak() : i32[] {
    let h = new Holder(…);
    return h.data();       // `h` is not destroyed -> the leak is "safe"
}
```

The compiler chooses the leak rather than the double free. It is the right side of conservativeness, but it is **a leak in a perfectly normal idiom**, and nothing signals it.

**Why it is a problem.** A getter that returns a field is a daily pattern. The consequence is a leak of the whole object (not only of the field), silent, visible only with a profiler. The doc presents it as an accepted choice, which is honest but does not make the code correct.

**Proposed target.** Make the case **visible and correctable**:

1. **The getter that returns an owned field is an error** (**E0519**) with a hint:
   ```
   E0519 : `data` returns the owned field `buf`, so the caller would outlive its owner.
           hint: return `Shared<T>`, or `return copy self.buf;`, or declare `fn data(own self)`.
   ```
2. Or, if one wants to keep the idiom, require an explicit marker:
   ```axle
   fn data(self) : borrow i32[] { return self.buf; }   // borrow, lifetime tied to `self`
   fn data(self) : i32[]        { return copy self.buf; } // copy
   ```

The first option is cleaner: a getter that returns an owned field makes no sense without saying **how** the value survives its owner.

**Reflection.** It is a case where the language must choose between « accept and leak » and « refuse and explain ». The doctrine of the repository (« an error, not a leak ») leans towards refusing. The cost is a migration of the existing getters, which are probably few in the stdlib.

**Effort**: M · **Breaking**: yes · **Priority**: P1.

---

### M-16 — `Borrows` / `Consumes` inferred per call site: the signature depends on its callers

**Current state.** `shared-refcount.md:126-135`. Each `Shared<T>` parameter carries an `rc_convention`:

- default `Consumes`: the callee is assumed to co-own, so every store does an inc and the caller passes an owned reference;
- `Borrows` only if **two proofs** hold: non-retention in the body, and **caller-dominance** — every observed call site passes a stable place (local/param/self through projections);
- a parameter with no observed call site (public API, method, constructor, trait) stays `Consumes`.

Consequence: **adding a call** in another function can change the convention of a parameter, hence the inc/dec emitted, hence the performance. The contract of the function changes without its signature changing.

**Why it is a problem.** It is performance determinism: the same function, the same body, the same known callers produce different code depending on the set of calls that the analysis sees. Worse, the rule is **non-local**: a user of a library cannot know whether his call is « dominant » nor whether his addition removed an elision.

**Proposed target.** **The convention is written, not inferred.**

```axle
fn process(borrow cache : Shared<Cache>) { … }   // inc/dec elided, proved by the body
fn keep(consume cache : Shared<Cache>) { … }      // inc at the call, dec in the callee
```

- `consume` is the current default, made explicit.
- The caller-dominance analysis disappears: it optimises a case that the word `borrow` already makes safe.

**Reflection.** One can keep the inference as an **optimisation** (emit fewer ops when proved) without changing the contract: the word would state the semantics, the analysis would only remove dead ops. But then the elision must be **stable**: never depend on the callers. The rule « a parameter with no call site keeps Consumes » must disappear in favour of a fixed default.

**Effort**: M · **Breaking**: no (the words are additive) · **Priority**: P2.

---

### M-17 — Lambda captures are an arbitrary subset

**Current state.** `tour.md:992-1012`:

| Refused form | Error |
|---|---|
| parameter without type or context | E0730 |
| capture of an owning / non-scalar value | E0731 |
| write into a captured binding | E0733 |
| capturing closure passed to `spawn` or alive across `await` | E0734 |
| lambda referring to `self`, or capturing nested lambda | E0700 |
| `async (params) => body` | parse error |

Only scalars and `Shared<T>` are capturable. A lambda that wants to capture a copyable `struct`, a `string`, an `i32[]`, a `self`, or simply nest another one, is refused. For a language that puts lambdas in its surface, this is a half-delivered feature.

**Why it is a problem.** Any API that takes a callback and wants to capture a context (a buffer, a counter, `self`) is forced through explicit parameters or `Shared<T>` — that is, to change the signature of the API. `spawn`/`await` refuse capturing closures, so asynchronous code cannot use lambdas.

**Proposed target.** A step-by-step roadmap (that of the PDF I‑23, completed):

1. **Capture by value of every copyable type** (`struct`, `enum`, `i32[]` via deep copy or `Shared`) — E0731 falls for these types.
2. **Explicit capture of `self`**: `fn f(self) { let cb = (x) => self.n + x; }` captures `self` by counted reference if it is a `Shared`, by copy if it is a `struct`/`enum`, by explicit error otherwise. E0700 falls for `self` alone.
3. **`move` capture** for owned values: `let cb = move (x) => buf[x];` — the word `move` of M-07.
4. **Nested lambda**: allow a capturing lambda inside a capturing lambda, the environment being flattened.
5. **`async` lambda**: either implement it (`async (x) => …` = a local `async fn`), or document it as a definitive gap with a dedicated message (today: a raw parse error).

**Reflection.** Capturing an `i32[]` by value is a trap (costly deep copy); it is better to refuse it and require `Shared`, or make it explicit (`copy`). Capturing `self` is the most useful point: without it, object-oriented callbacks are impossible.

**Effort**: L · **Breaking**: no (extension).

---

### M-18 — No `Never`; `panicMsg : void`; three non-catchable aborts

**Current state.** `error-handling.md:593-616`:

- `panicMsg(msg)` is an FFI function of `std::ffi::runtime`, typed `: void`;
- « Axle has no diverging / `Never` type », so it cannot fill a value slot;
- a non-literal division by zero, an `a[i]` out of bounds, an OOM, a refcount overflow **abort** the process; no `catch` intercepts them.

Concrete consequences:

```axle
fn f(x : i32 | null) : i32 {
    if (x == null) { panicMsg("null"); }
    return x.value;      // the flow does not know that the branch is dead
}
```

Narrowing cannot rely on the abort; the compiler considers the rest alive. To obtain narrowing, one must `throw` an exception (unwind cost) or duplicate an `if`.

**Why it is a problem.** `panic` is the only means of saying « this path does not return »; without `Never`, it is unusable in an expression, does not narrow, and does not compose with `??`, lambdas, or exhaustive `match`. It is a typing gap, not sugar.

**Proposed target.** A pre-imported intrinsic, typed `Never`:

```axle
fn f(x : i32 | null) : i32 {
    if (x == null) { panic("null"); }   // `panic(msg) : Never` — non-returning branch
    return x.value;                     // narrowing applied
}
```

- `panic` is an **expression** of type `Never` (compatible with any slot, like `throw`).
- It is not part of the `!` contract (it is not an exception).
- `panicMsg` remains a deprecated FFI alias (it is used by the stdlib, `tour.md:1059`).

**Reflection.** `Never` also serves `throw` (a `throw` expression should be `Never`, not `void`), exhaustive `match` on a `Never` (absurd), and functions that never return (`exit()`). It is a missing typing brick, not a comfort.

**Effort**: S · **Breaking**: no · **Priority**: P1.

---

### M-19 — Mutable alias not rejected; `mut` is not exclusive

**Current state.** `philosophy.md:82-90` and `:162-167`: two `mut` borrows of the same object are not rejected; the lattice is « branch-aware, not value-aware ». The compiler does not rely on their absence: `noalias` is emitted only for a sole `own` parameter.

```axle
fn f(mut a : Cache, mut b : Cache) { a.n = 1; b.n = 2; }
let c = new Cache();
f(c, c);        // accepted: two muts on the same object
```

**Why it is a problem.** It is not a compilation bug (the compiler is conservative), but it is an **ergonomic promise** that is not kept: a developer coming from Rust believes that `mut` is exclusive and that the compiler will prevent two concurrent mutations. Here, `mut` only means « can write », not « unique write ». The « no borrow checker » doctrine is accepted, but then **the contract must be named**: `mut` = write access, not exclusivity.

**Proposed target.** Two options, to be settled:

- **A (recommended)**: keep the current semantics and **write the rule** in the user doc, next to `mut`: « `mut` is not exclusive; two `mut`s on one object are accepted; do not use them to prove uniqueness — use `own`. » And rename the axis in the internal docs: `MutBorrow` rather than « mutable borrow » (which evokes `&mut`).
- **B**: introduce `unique` / `exclusive` for a proven unique access, and reserve `mut` for non-exclusive writes. More costly, but makes `noalias` explicit.

**Reflection.** Option A is enough as long as the doc does not promise exclusivity. The real risk is letting it be believed that `mut` is a Rust `&mut`; it is the kind of false friend that produces data races. The `spawn` diagnostic (E0509) already protects against inter-thread leaks, but not against concurrent mutation of a `Shared` (X-05).

**Verified: execution** (n1, n2: two `mut`s on the same object compile and run). The question is staged in §1007.

---

## 3. Determinism: what changes without touching the line

### X-01 — A `spawn` elsewhere makes all the refcounts of a class atomic

**Current state.** `shared-refcount.md:166-174` and `refcount-and-transitions.md:83-103`. The thread-locality analysis is **per class**:

- it starts from the `spawn` / `Thread::run` / `Thread::create` sites and from the `extern` signatures;
- it closes over the graph of fields;
- `thread_local = universe \ escaping`;
- atomicity is stamped on each `RefcountInc` / `RefcountDec` (`Atomic` or `Plain`).

So:

```axle
class Node { … }
fn hot() { let a = share new Node(); for (…) { let b = a; … } }  // Plain
// … someone adds elsewhere:
fn startup() { spawn worker(); }   // if `worker` touches Node, every `Node` becomes Atomic
```

The cost of `hot()` changes because of a line added in another function. The decision is *over-approximated*: a `spawn` whose target never touches the object is enough.

**Why it is a problem.** An optimisation that depends on the whole program is a non-local optimisation; it makes benchmarks unstable and regressions impossible to bisect. The developer cannot say « this `Shared` is local, leave it non-atomic ».

**Proposed target.** An explicit choice, by construction:

```axle
let n = Shared::local(Node());    // user promise: never shared between threads
                                  // proved by sema (error if the handle reaches a spawn)
let n = Shared::atomic(Node());   // forces atomicity even if the analysis would have judged it local
```

`Shared::local` is **verified**: if the handle reaches a thread boundary (spawn, Thread, extern, global), it is an error, not a silent promotion. The default analysis stays, but the user can contradict it in both directions, and the contradiction is a diagnostic.

**Reflection.** It is the same pattern as M-13 (tier): inference for comfort, a verified annotation for control. The difference is that atomicity is a property of the **handle**, not of the class: `Shared::local` on a handle suffices to fix the cost of that handle, and the analysis no longer has to choose for the whole class.

**Effort**: S · **Breaking**: no. The ledger entry is §487.

---

### X-02 — The recognition of argument moves is split across two drivers that depend on the shape

**Current state.** `transitions.md:197-211`. When a constructor is **spliced** (`ctor_inline`: a sequence of `self.field = rhs`), each field becomes an `Assign` to a `Field` lvalue, which the move collector recognises (`apply_store_consume`). When it is not (an `if`, a loop), the allocation survives with its arguments and it is `allocation_ctor_args` that decides (`apply_alloc_consume`). The two drivers are **complementary** — each sees a shape that the other does not see — and the code of `moved_out.rs:444-463` carries a test (`ctor_arg_tests`) that fails if the sample is one day spliced and no longer covers the rule.

**Why it is a problem (fragility, not an observed divergence).** I did not find a case where the two drivers give different verdicts: the doc presents them as complementary and the non-vacuity test keeps the sample. The risk is structural: an **optimisation transform** decides which shape reaches the collector, hence which driver applies. If `ctor_inline` gains or loses a case one day, the coverage changes, and only the existing guard signals it. The « Unverified » note (`transitions.md:250-253`) moreover concerns the exclusion of a derived class and of a projection, not the move itself.

**Proposed target.** The fact (`allocation_ctor_args`) is **stamped before** `ctor_inline`, on the allocation and the original constructor; both drivers read the same fact. The transform can then rewrite the shape as it wishes: the recognition of the move no longer depends on what remains after splicing.

**Reflection.** It is the application of the rule « sema decides, codegen transcribes » inside sema: a transformation pass must not decide a fact that another pass reads. The general rule: ownership facts are computed **before** the shape transformations, or copied onto a stable node (the allocation), never read on a shape produced by an optimisation.

**Verified: code** (`moved_out.rs`, `transitions.md`) — **no divergence reproduced**; the finding is classed as fragility. **Effort**: S · **Breaking**: no. The ledger entry is §507.

---

### X-03 — Four cleanup systems, four scopes

**Current state.**

| Mechanism | Scope | When it runs | Example |
|---|---|---|---|
| field / object destructor | end of the object's life | scope exit, dec=0, arena rewind | class `drop()`, synthesised dtor |
| `defer` | the **block** that registers it | at block exit (return, throw, break, continue, fall-through) | `defer r.close();` |
| `finally` | the **`try` construction** | at any exit of the `try` (return, catch, rethrow) | `try { … } finally { … }` |
| `try (r : T = init) { … }` | `try` block | `close()` in reverse order | `Closeable` resource |
| arena rewind | frame / loop iteration | at the end of the frame or of the turn | `ArenaAlloc` allocations |

These mechanisms compose, but their relative orders are documented in paragraphs (`error-handling.md:470-487`, `memory.md:477-507`) and are not obvious: `defer` first, then `finally`; the destructor after the `defer` written under the declaration; the arena dtor at the rewind (late).

**Why it is a problem.** Four ways to say « clean up » and four different scopes is a lot for a single question. A user must choose between `defer` (block), `finally` (try), `try-with-resources` (Closeable), and the destructor (object). The rule « `defer` in a loop runs at each iteration » surprises; « the arena destructor runs at the end of the function » also surprises.

**Proposed target.** Keep the four (they answer distinct needs), but **a single priority table** in the doc, and two additions:

- `drop x;` for the explicit point of destruction.
- `arena { … }` (M-13) for the explicit arena scope.

And a single rule: **at the exit of a scope, the order is LIFO over all the records** (defers, finally, destructors, closes), which is already largely true but scattered.

**Reflection.** One cannot reduce to a single mechanism: `defer` is an instruction, `finally` is a clause, `try-with-resources` is sugar over `Closeable`, the destructor is a property of the type. But one can reduce to **a single ordering rule** and a single page.

**Effort**: M · **Breaking**: no. The ledger entry is §1012 (staged).

---

### X-04 — OOM policy differs by tier

**Current state.** `memory.md:553-560` and `shared-refcount.md:86`:

| Allocation | Failure |
|---|---|
| object / `Shared<T>` | process abort |
| arena | the runtime may raise `IllegalStateException`, but the emitted check terminates the process first |
| string buffer | returns a null sentinel and raises `IllegalStateException` via marshalling; « depends on the lowering, not uniform » |
| stack | never fails (the frame is already there) |

**Why it is a problem.** The same question (« what happens if memory runs out? ») has three answers depending on the tier, and one of them is explicitly non-uniform. A program cannot be written to handle OOM portably.

**Proposed target.** A single policy, documented and applied: **abort** for every allocation, as `Box::new`/`Rc::new` in Rust. OOM is an unrecoverable state; a catchable exception gives the illusion of a control the runtime does not have. If a catchable variant is wanted, it must be an explicit type (`tryNew`), not a difference of tier.

**Reflection.** Abort is already the majority choice; making it uniform removes the `IllegalStateException` branches of the marshalling and simplifies the doc. The case « string buffer returns null » must be converted to abort, or to an explicit `Nullable` — not a mixture.

**Effort**: S · **Breaking**: no. The ledger entry is §1013 (staged).

---

### X-05 — `Shared` published by a global: a latent hypothesis, not a reachable unsafety

**Current state — corrected after verification.** `shared.md:745-750` and `refcount-and-transitions.md:228-233` document that the atomicity analysis does not read global variables, and advise not to publish a `Shared<T>` there.

On checking the surface, this warning is **unreachable today**: Axle has no mutable global. A class `static` is a constant `E0720` (literal initialiser only), and a `static` cannot carry `share new C()`:

```axle
class Holder { pub static G : Shared<C> = share new C(); }   // E0720 (gl2)
```

No source path therefore places a `Shared<T>` in a global. The hole is **latent**: it will become real the day a mutable global exists (ledger `§38`: a `static` is a constant, not storage). The doc must state it as a hypothesis, not as a trap the user can trigger.

**Why it is a problem (all the same).** The `Free`/escape correction shows that the doctrine « an analysis that cannot decide votes the safe side » is not held everywhere. Here the analysis votes `Plain` (non-atomic) on a shape it does not see, and the instruction « do not do that » is the only guard. The right gesture is not an immediate correction, it is a **latency assertion**: the day a mutable global is introduced, the analysis must read the globals table or refuse the publication.

**Proposed target.** Do not touch the analysis now. Record the hypothesis in `reference.md` (§0.06, « latent hypotheses, sound today ») with the trigger: *the day a mutable global exists, the atomicity analysis must read it*. And if a mutable global arrives, `Shared::atomic` (X-01) becomes mandatory on the published form.

**Reflection.** I had classed this finding `S1` and « unsafety »; the verification reclassifies it as a **latent hypothesis** (S3). It is a lesson of method: a doc that describes a risk must say whether the surface can express it. A warning against an impossible program is dead documentation.

**Verified: execution** (gl1 → E0720) + **code** (`thread_locality/seed.rs`: seeds `spawn` + `extern`, no global). **Effort**: S · **Breaking**: no · **Priority**: S3 (to record, not to correct). The ledger entry is §487.

---

### X-06 — `refcount_pair_is_net_zero` elision: adding a read changes the emitted ops

**Current state.** `shared-refcount.md:116`: a `Shared<T>` binding that aliases an earlier-declared binding, is never reassigned, and is read **exactly once as the receiver of a projection**, is stamped `refcount_pair_is_net_zero`; both halves (inc + dec) are removed. It is a « throwaway name » (`let alias = cur; … alias.value`) that becomes a simple read.

**Why it is a problem.** A refcount operation disappears or appears according to the **number of reads** of an alias. Adding a `println(alias.n)` later (one more read) restores the pair. The semantics are correct in both cases, but the cost depends on a harmless edit, and the profile changes.

**Proposed target.** Keep the elision (it is sound and useful), but **do not make it depend on a future read**: the elision must be a decision local to the declaration (`let alias = cur;` with a single use in the scope), not a global property of the binding. If a second use appears, the compiler can keep the elision and emit the inc at the second use, rather than restoring the whole pair.

**Reflection.** It is an optimisation case that does not need to be deterministic to the bit, but it should not change the **shape** of the code emitted for an alias. The true contract is: « an unescaped alias costs zero in the usual case » — not « the number of ops depends on the number of reads ».

**Effort**: M · **Breaking**: no. The ledger entry is §508.

---

## 4. General syntactic consistency

The findings below overlap the PDF; each is verified in the repository and given a target. The `S-` identifiers are local to this document.

### S-01 — `==` converts, `===` is not identity, and aggregates are refused

**Status (0.23.0).** `==` no longer converts on the type of its operands (see CHANGELOG 0.23.0), and `===` is reference identity (`CHANGELOG.md:L179`). `@derive(Eq, Hashable)` applies to a struct and an enum as well as a class (`.claude/docs/language/expressions-and-control-flow.md:50`). The refusal of `==` on aggregates (E0761) remains open (§1003, §582). The table and the target below are the record of the reasoning.

**Current state.** `tour.md:487-517`, `conventions.md:378-381`, `expressions-and-control-flow.md:25-40`:

| Receiver | `==` | `===` | Other |
|---|---|---|---|
| `enum` | compares the tag | — | — |
| `string` | content | content | `.equals()` |
| `class` | **address** | address | `.equals()` if `@derive(Eq)` |
| `struct` / tuple / `T[N]` / SIMD | **E0761 refused** | E0761 | — |
| `T \| null` | direct comparison, `null != v` is true | — | — |

Five regimes, two operators, plus `equals()`. `===` is not « referential identity »: on a `string` it compares the content, like `==`; on an object it compares the address, like `==`. It brings nothing for these two cases, and its only effect is to refuse widening (`i32 === i64` → E0772).

**Why it is a problem.** The developer must remember a five-line matrix for the most used operator of the language. `if (a == b)` on a class does not mean « same value », and on a struct does not compile; `@derive(Eq)` + `.equals()` is a third path. It is exactly the « five regimes for one operator » of the PDF (I‑01).

**Proposed target.** **One structural equality, one explicit referential identity.**

```axle
if (a == b) { … }        // same value: struct field by field, enum tag+payload,
                         // class: content if @derive(Eq), otherwise a compile error
if (a is b) { … }        // referential identity (same object), classes/handles only
```

- `==`: same static type, **no conversion** (S-02), structural for `struct`/`enum`, and for a class: either `@derive(Eq)` (the compiler calls `equals`), or an error that says « compare the identity with `is`, or add `@derive(Eq)` ».
- `is`: reference identity, only for pointer types (class, `Shared`, `T | null`).
- Remove `===`. Only one equality operator remains, and `is` says what it does (the word is already a type-test operator, which is coherent: « is this the same object »).
- `.equals()` remains the class API, but `==` calls it; one no longer has to choose.

**Reflection.** `@derive(Eq)` on a class is necessary because a class has an identity: two distinct objects with the same fields are not equal. The default `==` = `is` would be simpler, but it would make `if (a == b)` silently false for two « equal » objects — Java's trap. It is better to require `@derive(Eq)` and refuse otherwise, with a hint. It is a migration cost (each class `==` without derive becomes an error), but a cost that **reveals** ambiguous comparisons.

**Effort**: M · **Breaking**: yes · **Priority**: P1. The ledger entries are §582 and §1003.

---

### S-04 — Optional parentheses everywhere, and an undocumented C-style `for`

**Current state.** The parser accepts two spellings for almost every control head:

| Form | Both work | Proof |
|---|---|---|
| `if` | `if (cond) {` and `if cond {` | `statements/if_stmt.rs:15` |
| `while` | `while (cond)` and `while cond` | `statements/loops.rs:249-250` |
| `do‑while` | same | `loops.rs:276-277` |
| `match` | `match (x)` and `match x` | `statements/match_stmt.rs:25` |
| `for` | `for (i of xs)` and `for i of xs` | `loops.rs:19-44` |
| `for` C-style | `for (i = 0; i < 10; i = i + 1)` and without parentheses | `loops.rs:34, 124` |

The user tour **never** shows the C-style `for`, nor the form without parentheses, nor the typed pattern `for (i64 x of nums)`. These are supported but invisible spellings: a beginner discovers them by chance, and a code review sees two styles with no rule.

**The C-style `for` is half-broken — verified at run time.** The idiomatic form `for (let i = 0; …)` parses, but the binding is **immutable**, so the step `i = i + 1` fails with **E0004** (`c3`). `for (mut i = 0; …)` and `for (i32 i = 0; …)` are parse errors. The only usable form declares the variable **before** the loop:

```axle
let mut i = 0;
for (i = 0; i < 3; i = i + 1) { … }    // c3b: compiles and runs
```

It is a syntax that exists, that the doc does not show, and whose natural form does not work.

**Why it is a problem.** It is the PDF's I‑04 applied to control heads: « any operation that admits two syntaxes will produce four in a team ». The formatter **normalises** (verified: `axle fmt` rewrites `if cond` into `if (cond)` and `for i of` into `for (i of)`), so the team converges — but the language accepts both, the doc and the examples diverge, and the C-style `for` is a duplicate of `while` + `init` that, moreover, does not allow declaring its loop variable.

**Proposed target.** **One spelling, chosen and applied to the parser.**

```axle
if cond { … }
while cond { … }
do { … } while cond;
match x { … }
for (i of xs) { … }          // `for…of` keeps its parentheses; that is its form
```

- Refuse the form without parentheses for `for…of` (it is already the documented form).
- **Remove the C-style `for` from the surface**: `for (i = 0; i < n; i = i + 1) { … }` is written `let mut i = 0; while (i < n) { …; i = i + 1; }`. If one wants to keep it, it must accept `for (let mut i = 0; …)` and be documented — but then three clauses must be justified against a `while`.
- The typed pattern `for (i64 x of nums)` is redundant with inference; if it is needed for a generics case, document it.

**Reflection.** The choice « with or without parentheses » is not neutral: without parentheses, `if x { }` clashes with the struct literal `P { … }`, which the doc resolves by position (`classes-and-structs.md:170-180`). With parentheses, the rule is unnecessary. Coherence leans towards **mandatory parentheses** on `if`/`while`/`for…of`, and **none** on `match` (already documented without). One style, one rule.

**Effort**: S · **Breaking**: yes (existing code with the other form) · **Priority**: P2. The ledger entry is §1005.

---

### S-05 — `:` has seven roles, two spacing conventions

**Current state.** `declarations.md:7-17`, `tour.md:610-625`, `annotations.md`:

| Role | Example |
|---|---|
| variable annotation | `let x : T` |
| return type | `fn f() : i32` |
| class base / traits | `class A : B, T` |
| enum backing | `enum E : i8` |
| generic bound | `<T : Trait>` |
| catch annotation | `catch e : Type` |
| tuple label | `(w: i32, h: i32)` |

And two spacings: `x : T` (space before and after) for params/fields, `(w: i32)` (no space before) for tuple labels, `@vectorize(width: 4)` (no space before) for named annotations, `@link(symbol = "write")` (equals) for the FFI.

**Why it is a problem.** Seven roles is not fatal in itself (many languages share `:`); two spacings for the same glyph in the same file is. The PDF (I‑04) proposes reserving `:` for annotations and using `->` for the return. It is the right direction: `fn f() -> i32` visibly separates « what I receive » from « what I return », and `:` remains an annotation marker.

**Proposed target.**

```axle
fn add(a : i32, b : i32) -> i32 { … }       // return with ->
class Sprite : Node, Renderable { … }       // supertypes: (unchanged)
enum Level : i8 { … }                       // backing: (unchanged)
struct P { x : i32, y : i32 }               // fields: (unchanged)
let size : (w : i32, h : i32) = …;          // labels: space after the name, like fields
catch e : IOException { … }                 // catch: (unchanged)
```

And **a single spacing rule**: `name : Type` everywhere (space before and after), including in tuple labels and named annotations. The formatter applies it.

**Reflection.** `->` for the return is an important but mechanical surface change (the parser already prints `: i32`; the formatter and the samples follow). It has a real benefit: in `fn f(x : T) : U ! E`, the second `:` is ambiguous at first glance; `->` says « returns ». It is also what Rust, Swift, Kotlin and TypeScript do (for function types) — the learning argument plays in its favour.

**Effort**: M · **Breaking**: yes · **Priority**: P2. The ledger entry is §1005 (several grammars).

---

### S-07 — The supertype list has three meanings

**Current state.** `tour.md:120-146`, `declarations.md`: after `:`, the first element is the base class, the others are traits; for an `enum`, the first is the backing type; for an `exception`, the first is the base class. The reader must know the declaration keyword to interpret the list.

```axle
class Sprite : Node, Renderable, Serialisable { … }   // Node = base, the rest = traits
enum Level : i8, Area { … }                          // i8 = backing, the rest = traits
exception ConfigError : AppError { … }               // AppError = base
```

**Why it is a problem.** One same syntactic position changes nature according to the keyword: the PDF (I‑06) classes it `S2`. A tool (formatter, LSP, refactoring) must know the declaration to read the list; so must a human.

**Status (0.23.0).** The base-class form with `extends` is shipped (the decisions file, point 3.2, and CHANGELOG 0.23.0). The enum backing still shares the list with the traits (probe r2 in the appendix).

**Proposed target.** **Give the enum backing a clean place.**

```axle
enum Level(i8) : Area { … }          // backing in the parentheses of the name
class Sprite : Node, Renderable { … } // a single meaning for `:`
exception ConfigError : AppError { … } // (unchanged)
```

`enum Level(i8)` reads as a parametrised construction; the `:` only contains supertypes (at most one base class, the rest traits). It is also closer to the Scala/Swift model for the backing.

**Reflection.** The alternative `enum Level { backing : i8; … }` is more verbose and mixes the type declaration with the body. `enum Level(i8)` is the best compromise. If the change is too costly, the minimal variant is to keep `enum Level : i8` but to **forbid** mixing backing and traits in the same list (`enum Level : i8, Area` would become an error, with `impl Level : Area { … }` as replacement). This removes the positional ambiguity without changing the grammar.

**Effort**: S · **Breaking**: yes · **Priority**: P2. The ledger entry is §1005 (enum backing position, API-28).

---
### S-10 — `const`, struct default, class default: three constant evaluators

**Current state.** `declarations.md:186-214`, `types.md` / `classes-and-structs.md:170-190`:

- `const NAME : T = v;` and `static` field: folded by `eval_const_expr` (`hir_builder/passes/global_const_eval.rs`), which accepts unary and binary operators over literals; anything else is **E0720**;
- **struct** default: a literal, operators on literals, `::` path (`Mode::On`), and a literal of another struct built from those (a syntactic gate, `hir_builder/type_def/field_default.rs`, E0760);
- **class** default: not restricted (because it is prefixed to each constructor).

Two grammars remain for the same notion of constant: the global folder and the struct-default gate.

**Why it is a problem.** The struct default and the global initialiser now share no evaluator, so the same expression can be accepted in one site and refused in the other when their grammars drift. The PDF (I‑09) proposes a single evaluator: literals, pure operators on constants, `::` paths. It aligns the sites.

**Proposed target.**

```axle
const MAX : i32 = 1000;
const PAGE : i32 = 2 * 8;               // accepted
const NEG : i32 = 0 - 5;                // no more special « -5 » case
struct Grid { size : i32 = PAGE; }      // accepted (const path)
class Buf { cap : i32 = MAX; }          // accepted
```

**Status (2026-11-29).** `const` and `static` share `eval_const_expr` and accept `2 * 8`; the struct default has its own gate and the class default is unrestricted. The target is one evaluator for all four sites.

A single evaluator shared by `const`, `static`, struct and class defaults.

**Reflection.** The only delicate case is the struct default, which is lowered **at the site of the literal** and not at the declaration (because it reads the scope of the site). A single evaluator does not change this point: it evaluates a **closed** expression (constant), so the scope does not matter. That is what makes the unification possible.

**Effort**: S · **Breaking**: no (additive; the negation stays accepted). The ledger entry is §38.

---

### S-11 — `if` is a statement, `match` and `?:` are expressions

**Current state.** `tour.md:497-504`: « `cond ? a : b` is the conditional expression … an `if` is a statement, so there is no `let x = if …` form ». `match` is an expression (`tour.md:410-421`).

**Why it is a problem.** Two neighbouring choice constructions have opposite statuses. The nested `?:` quickly becomes unreadable; the `match` on a boolean is a detour. The PDF (I‑10): all the languages cited as mirrors (Rust, Kotlin, Swift) do the opposite.

**Proposed target.** `if` becomes an expression, like `match`:

```axle
let level : i32 = if (lum > 0.5) { 7 } else { 3 };
let (tint, shade) = if (fuse >= 0) { ("charged", "gold") } else { ("plain", "green") };
```

Both branches must produce a common type (or `Never`), otherwise a typing error. `?:` remains as a shortcut, or disappears if one wants a single form of choice.

**Reflection.** An `if` expression requires that **all** the branches produce a value, so an `if` without `else` remains a statement (type `void`) and cannot be used as a value. It is Rust's rule; it is simple. One must also decide the `;`: `let x = if cond { 1 } else { 2 };` — the `;` ends the declaration, not the `if`.

**Effort**: M · **Breaking**: no (extension) · **Priority**: P1. The ledger entry is §71.

---

### S-12 — `for…of` refuses a string and a range held in a variable

**Current state — corrected after verification.** `tour.md:394-403`, `expressions-and-control-flow.md:120-145`:

- a **string** is not iterable (E0517): `for (c of s)` is refused; one must write `for (i of 0..s.length) { let c = s[i]; }` (`c1`, verified);
- a **range held** in a variable, a field or a call result is refused (E0517): one must write it in the header (`for (i of 0..n)`) (`c2`, verified);
- `T | null` is refused (E0517).

**Correction**: I had repeated from the PDF that a « typed iterator » was refused. That is false: a class that declares `hasNext`/`next`, with or without `: Iterator<T>`, is iterable and the loop runs (`z3`, `z4`: exit 0). The protocol works; it is not a refusal.

Yet « ranges are first-class values » (`tour.md:537`). A range is a value, but not iterable when named.

**Status (0.24.0).** A range held in a variable, a field or a call result is iterable as of 0.24.0 (`for (i of r)`, CHANGELOG 0.24.0, « A range is a value and a type »). The string case and the nullable case remain open.

**Why it is a problem.** The PDF (I‑11): two refusals where the data model promises the reverse; each « Limits » page inventories them. The `string` case is the most visible: `for (c of s)` is the most natural loop, and it is forbidden.

**Proposed target.** **Iterate everything that is iterable, whatever the channel.**

```axle
for (c of s) { … }            // c : char (UTF-32, code-point order)
let r = 0..n;
for (i of r) { … }            // a range is a value, hence iterable
for (x of it) { … }           // any type that declares the protocol (already supported, z3/z4)
for (x of maybe) { … }        // `T | null`: zero or one iteration (or an explicit refusal, but documented)
```

The only refusal that remains defensible is `T | null` (the « absent » vs « empty » ambiguity); it must then be uniform and documented. The evaluation of the range is done **once**, bounded, which is already the case.

**Reflection.** Iteration over a `string` must choose: code points (`char`, O(n) with UTF‑8 decoding) or bytes. The `char` type is UTF‑32 (`tour.md:187`) and `s.length` is in code points; so `for (c of s)` must produce `char` values (code points), not bytes. For bytes, `s.byteAt(i)` or an explicit `byte[]` view.

**Effort**: S · **Breaking**: no (extension). The ledger entry is §230 (`for…of`).

---
### S-13 — No loop labels

**Current state.** `tour.md:391-392`: « a `break` or `continue` applies to the innermost enclosing loop ». Leaving two loops requires a boolean flag tested at each level, or a factoring into a function.

**Why it is a problem.** The PDF (I‑12): the cost of the flag is real (a mutable state, two tests, a reader who must reconstruct the intent). Labels are standard since Java (1995) and present in Rust, Go, Kotlin.

**Proposed target.** Optional labels, a purely additive extension:

```axle
outer: for (r of rows) {
    for (c of r.cells) {
        if (c.id == needle) { break outer; }
    }
}
```

**Reflection.** The grammar is small: an identifier followed by `:` before `for` / `while` / `do`, and `break ID;` / `continue ID;`. No impact on existing code. It is one of the rare `S` findings where the target is immediate.

**Effort**: S · **Breaking**: no · **Priority**: P2 (easy). The ledger entry is §251.

---

### S-14 — Two spellings of a string literal, both interpolating

**Current state.** `tour.md:235-246`, `types.md:80-112`: `"…"` and `` `…` `` lex **the same token**, both support `${…}`, and the only difference is that the backtick crosses newlines. Two spellings for one token, hence two stylistic choices with no added value.

**Why it is a problem.** The PDF (I‑13): this goes against the expectation formed elsewhere (Rust: backtick = raw, JS: template). A backtick copied from a shell with a bare `$` is read as an Axle interpolation. Two spellings for one token multiply the choices without benefit.

**Proposed target.** **Keep `"…"` as the only interpolated literal; reserve the backtick for multi-line raw text** (no interpolation, no escapes): SQL, regex, long texts.

```axle
println("hi ${name}");      // interpolated, the only one
let sql = `SELECT id, name
           FROM users`;      // raw multi-line: neither ${} nor escapes
```

**Reflection.** The alternative — removing the backtick — leaves interpolation without a multi-line form. The raw backtick is useful and matches the expectation (Rust raw string, JS template literal without interpolation). The change is breaking for existing interpolated backticks, but the corpus is small.

**Effort**: S · **Breaking**: yes · **Priority**: P3. The ledger entry is §472 (I‑13).

---

### S-15 — Frozen argument labels, no default values

**Current state.** `declarations.md:232-260`: an argument can carry the name of the parameter (`checker(size: 128, cells: 8, …)`), but the label **annotates a position** and does not move the value: `checker(cells: 1, size: 2)` is E0745. No default values: `p2 : T2 = v` is not read (`declarations.md:276`). Constructor overloads exist (`tour.md:92-116`), with a widening ambiguity (E0774).

**Why it is a problem.** The PDF (I‑16): the worst of both worlds — writing the labels and respecting the declaration order. The label loses half of its value (it does not allow reordering). And the absence of defaults forces families of names (`appendI32`, `appendI64`) or ambiguous overloads.

**Proposed target.** **The label reorders as soon as all the arguments are labelled; the parameters may have a default.**

```axle
class Texture {
    pub px : i32;
    constructor(size : i32 = 128) { self.px = size; }
}
Texture::checker(cells: 8, a: orange, b: brown, size: 2);   // reordered, legal
```

- Reordering requires that **all** the arguments be labelled (otherwise an ambiguity of evaluation order). Evaluation stays in **source** order, each argument bound to a temporary before the call — exactly the argument that `declarations.md:245-254` gives today to refuse; it becomes the solution.
- Default: a constant expression (`E0760` reused), lowered at the call site or in the constructor.
- Constructor overloads become unnecessary in the « default » case; E0774 disappears for that case.

**Reflection.** It is a costly change with a high ergonomic gain: configuration APIs (text, HTTP, collections) are made of named parameters with defaults. In their absence, the stdlib invents overloads and families of names, which costs more to maintain than the mechanism.

**Effort**: M · **Breaking**: partial (additive for the defaults; the reordering is an extension). The ledger entry is §253 (default parameter values).

---

### S-16 — No recursive ADTs

**Current state.** `.claude/docs/language/enums-and-matching.md:63-76` and `docs/src/language/enums.md:149-160`: an enum payload accepts a scalar, an enum without payload, a string, an owned object, `Shared<T>`/`Weak<T>`, `T[]`. It **refuses** an enum that itself carries a payload (E0001, `enum_payload_unsupported`), a struct, a tuple, a `T[N]`, a vector.

```axle
enum Expr {
    Num(f64),
    Add(Expr, Expr),     // E0001 — enum payload carrying a payload
    Pair(Point),         // E0001 — struct payload
}
```

It is impossible to write an AST, a JSON, a decision tree — that is to say the primary use of an exhaustive `match`. One must go through `Shared<Inner>` and a class, which imposes refcount, allocation, and an indirection at each node.

**Why it is a problem.** The PDF (I‑14) classes it `Critical`. The language sells exhaustive `match` as its showcase, then forbids half of its applications without a costly workaround. A recursive enum is the textbook case of algebraic typing.

**Proposed target.** **Automatically box what does not fit inline.**

```axle
enum Expr {
    Num(f64),
    Add(Expr, Expr),          // boxed by the compiler: the variant carries a pointer
    Pair(Point),              // admissible struct, inline if small
    List(Expr[]),             // boxed dynamic array
}
```

- The enum remains a **value** (tag + union); the variant that contains a non-inline payload carries a **pointer** to the payload, as `Shared` already does.
- An explicit `indirect` marker may be offered for recursion (the Swift `indirect` model), but it must not be necessary.
- The teardown follows: `DropEnumPayload` frees the variant's box.

**Reflection.** The implementation is a real workstream (layout, teardown, match on a boxed payload, FFI). But it is the finding that conditions the credibility of `match`: without it, the language cannot model its own AST. If the budget does not follow, a useful intermediate step is to allow `enum Expr { Add(Shared<Expr>, Shared<Expr>) }` explicitly (it is already possible) and to **document it as the ADT pattern** — but this does not replace automatic boxing.

**Effort**: M · **Breaking**: extension · **Priority**: P0 (credibility of the language). The ledger entry is §78.

---

### S-17 — `@derive` limited to non-generic classes

**Current state.** `tour.md:1450-1453`: `@derive` on a `struct` or an `enum` is refused (E0012); on a generic class, not supported; on an `exception`, refused. `@derive(Eq, Ord, Hashable, ToString, Clone)` synthesises field by field for a concrete class.

**Why it is a problem.** The value of a data type — a `struct Point`, an `enum Shape` — is precisely the one we want to compare, order, hash, display. Each page concerned refers to writing the members by hand: the boilerplate that `@derive` exists to kill is preserved exactly on the types that need it most. For generic classes, the constraint `T : Eq` already exists (E0601).

**Status (2026-11-29).** `@derive(Eq, Hashable)` is shipped on a struct and an enum (`.claude/docs/language/expressions-and-control-flow.md:50`); `ToString`, `Ord` and `Clone` stay class-only (`ERR_DERIVE_VALUE_TRAIT`). Still refused: a generic class (`ERR_DERIVE_ON_GENERIC_CLASS`) and a generic struct or enum (`ERR_DERIVE_ON_GENERIC_VALUE`).

**Proposed target.** Extend `@derive` to the remaining traits on structs and enums (field-by-field generation, tag + payload for enums), and propagate the constraint to generic classes.

```axle
@derive(Eq, Ord, ToString)
struct Point { x : i32; y : i32; }

@derive(Eq)
enum Shape { Circle(i32), Rect(i32, i32) }
```

**Reflection.** The implementation for an enum must decide equality by tag + payload (natural) and order (order of the variants, then the payload). For `Hashable`, an enum must hash the tag and the payload. It is mechanical and bounded. An exception remains excluded (it implements no trait, E0609): it is a design rule, not a gap.

**Effort**: S · **Breaking**: no (extension). The ledger entry is §1003.

---

### S-18 — Four error protocols for the same out-of-bounds

**Current state.** `tour.md:1087-1093`, `conventions.md:218-249`, `error-handling.md:675-677`:

| Operation | Out of bounds |
|---|---|
| `a[i]` | process abort (not catchable) |
| `get(i)` | `T \| null` |
| `set(i, v)` | `bool` |
| `removeAt(i)` | `IndexOutOfBoundsException` (checked) |

And `replace` / `removeAt` / `substring` throw, `get` returns null, `set` returns false. Each call requires knowing the protocol of the precise member called.

**Why it is a problem.** The PDF (I‑17): four channels for one same condition; two paragraphs of convention doc for a rule that is not guessable. The operator `a[i]` aborts, but `removeAt` throws: the same out-of-bounds index has two behaviours depending on the spelling.

**Proposed target.** **One channel per intention.**

```axle
let x = xs.get(10);              // read: T | null
let ok = xs.set(10, v);          // write: bool
let rm = xs.removeAt(10);        // removal: T | null (no more exception)
let y = xs[10];                  // operator: abort (bug), documented as such
let z = xs.at(10);               // checked read: T ! IndexOutOfBoundsException
```

- Read: `T | null` (`get`).
- Write: `bool` (`set`).
- Removal: `T | null` (`removeAt`).
- `a[i]`: abort — it is a program bug, not a recoverable condition, and it is consistent with integer division.
- `at(i)`: the checked version, for the rare cases where one wants an exception.

**Reflection.** Changing `removeAt` from `throw` to `T | null` is breaking for the stdlib and the callers, but it removes the only « checked » exception that the language forces one to handle for a collection operation. The rule becomes: **an absence is a nullable, a bug is an abort, an exceptional recoverable condition is a `!`** — and each API chooses according to what it *means*, not according to the return type that suits it.

**Effort**: M · **Breaking**: yes (stdlib) · **Priority**: P1. The ledger entry is §1004.

---

### S-19 — The « value » protocol of the `catch`-expression

**Current state.** `error-handling.md:349-371`: the handler of `expr catch e { … }` must end with a **value-instruction** of the guarded type, written `value;` with the semicolon, or exit through `return` / `throw`. A handler that produces nothing is E0001.

```axle
let cfg = parse(text) catch e {
    defaultConfig();      // the last expression, with ;
};
let v = read(path) catch e { return fallback; };
```

**Why it is a problem.** The PDF (I‑18): the subtlety (last instruction = expression + semicolon) is asymmetric with `try`/`catch` (whose clauses may fall through) and is reported by a generic code E0001 rather than a dedicated diagnostic.

**Proposed target.** Treat the handler as a **block-expression**, aligned on `match` bodies:

```axle
let cfg = parse(text) catch e { defaultConfig() };   // last expression = value, without ;
let v = read(path) catch e { fallback };
```

A dedicated error code with a hint showing the expected form replaces E0001.

**Reflection.** The current form is correct but surprising: a `;` changes the meaning (statement vs expression). A block-expression that follows the rule of `match` is simpler. The cost is low (the parser already handles `match` blocks).

**Effort**: S · **Breaking**: partial · **Priority**: P2. The ledger entry is §1005.

---

### S-20 — `panicMsg` without `Never`

**Current state.** `error-handling.md:593-616`: `panicMsg` is typed `: void`; « Axle has no diverging / `Never` type », so it cannot fill a value slot.

Taken from M‑18: it is a typing problem that affects narrowing and composition. **Target: a pre-imported `panic(msg) : Never`**, `panicMsg` as a deprecated alias.

**Effort**: S · **Breaking**: no. The ledger entry is §497 (with §472 for the `Never` type).

---

### S-21 — Three annotation-argument grammars

**Current state.** `annotations.md`:

```axle
@derive(Eq, ToString)         // positional
@vectorize(width: 4)          // named with colon
@link(symbol = "write")       // named with equals
```

Three mini-grammars for the same role, documented on three different pages (tour, SIMD, FFI).

**Why it is a problem.** The PDF (I‑26): each author of an annotation must choose, and the reader must recognise all three. It is not a bug, but it is unlearned surface.

**Proposed target.** **A single named form `key: value`; the positional form remains admitted for set-annotations (`@derive`).**

```axle
@derive(Eq, ToString)         // positional (set)
@vectorize(width: 4)          // named
@link(symbol: "write")        // named, same punctuation
```

The FFI link joins `@vectorize` with the same spelling; the FFI page is corrected in the same pass.

**Effort**: S · **Breaking**: no (the two forms can coexist for one version). The ledger entry is §1005.

---

### S-22 — `E0001` catch-all

**Current state.** `types.md:288-305`, `enums-and-matching.md:190-200`, `error-handling.md`: `E0001` covers « non-exhaustive match; range bounds of mixed kinds; struct/array/enum-carrying payload; non-boolean guard; null pattern on a non-nullable type; catch handler without value or exit; unproven downcast; various declaration conflicts ». Searching `E0001` in the doc leads to nothing unique.

**Why it is a problem.** The PDF (I‑25): editors cannot attach a stable help text; teams cannot cite a diagnostic. `E0501-use-after-move` already exists in the ownership domain: the format is proven.

**Proposed target.** **One code per diagnostic, or at least a category plus a stable name.**

- Generate the catalogue page from the compiler (the codes are in `error/code.rs` and the messages in `error/msg/*`), so that the doc does not drift.
- Reserve `E0001` for unclassifiable semantic refusals, and move the eight listed cases to dedicated codes.

**Reflection.** It is mechanical work of high diagnostic value: each stable code becomes citable in a review, a test, an editor message. The format `E0501-use-after-move` is the model.

**Effort**: M · **Breaking**: no (the codes change, not the program). The ledger entry is §1009.

---

### S-23 — Short module spellings, resolved by global uniqueness

**Current state.** `tour.md:1352-1357`: `use std::math;` is accepted as an alias of `use std::numeric::math;` **as long as the last segment is unique in the library**. A duplicate is E0014.

**Why it is a problem.** The PDF (I‑24): the validity of an import depends on the global state of the stdlib; a version adding a module whose last segment collides breaks user code, with no local line having changed. It is non-locality exactly where the module system exists to prevent it.

**Proposed target.** **Remove the short spellings**; require the full path (`use std::numeric::math;`). Rust and Go have no shortcut of this kind.

**Effort**: S · **Breaking**: yes · **Priority**: P2. The ledger entry is §254.

---

### S-24 — `type X = Y` is not a transparent alias

**Current state.** `.claude/docs/language/types.md:361-372`: an alias « gets its own `TypeId` and is a distinct type rather than a substitution for its target »; codegen gives it a one-field body (struct wrapper). It is a new nominal type, not an alias.

**Why it is a problem.** The word `type` and the word « alias » say the opposite of what the language does. A developer writes `type UserId = i64` and expects to pass a `UserId` wherever an `i64` is expected (or the reverse); he gets a distinct type and conversions. It is the kind of gap that produces design errors (or workarounds).

**Proposed target.** **Choose and name.**

- Either a true alias: `type UserId = i64;` is a transparent substitution (no TypeId, no wrapper).
- Or a nominal type: `newtype UserId = i64;` (or `distinct type`), with explicit conversions.

The second is often useful (units, ids); the first is what the word promises. Both can coexist, but each must say what it is.

**Effort**: S · **Breaking**: yes · **Priority**: P2. The ledger entry is §513.

---

### S-25 — Four levels for the verb « write »

**Current state.** `prelude.toml:20-122`, `console.axle:83-112`, `io.axle:963-977`: `print` / `println` / `eprint` / `eprintln` are pre-imported builtins; `Console::print` / `Console::println` exist in the Axle runtime; `PrintWriter.print` / `PrintWriter.println` exist in `std::io`; `eprintln` appears in `error-handling.md:297`.

**Why it is a problem.** The same verb at four levels (builtin, `Console`, `PrintWriter`, `eprintln`) without a rule for choosing. A beginner does not know which to use; a reader must know whether `print` is a function, a static method, or a keyword.

**Proposed target.** **One documented entry point** for the common case, and the others filed behind a type:

```axle
println("hi");                       // pre-imported builtin, common case
Console.errorln("boom");             // error output, named
let w = new PrintWriter(stream);     // stream
w.println("hi");
```

Remove `print` / `eprint` (keep `println` / `eprintln`) or document them as pairs. The rule: one verb, one level per intention (console vs stream), not four.

**Effort**: S · **Breaking**: no. The ledger entry is §1010.

---

### S-26 — `.length` property vs `size()` method

**Current state.** `types.md:129`: `string` exposes `.length` (code points) and `.byteLength` as **properties**; `ArrayList` exposes `size()` as a **method** (`conventions.md:24-27`: « `size()` not `len` »). `conventions.md` says « Stdlib follows mainstream OO conventions … every name maps to its expected shape (`size()` not `len`, `isEmpty()` not `is_empty`) ».

**Why it is a problem.** The announced rule (« OO methods ») is contradicted by `string.length`, which is a property. Two access forms for the same question. The justification is technical (`string.length` is a header read, not a call), but it should not leak into user syntax — or the same must hold for collections.

**Proposed target.** Choose one rule and apply it:

- Option A: `s.length()` and `s.byteLength()` (methods), consistent with `size()`.
- Option B: `.length` property for everything that is a header read (`string`, `T[]`, `T[N]`, `ArrayList`), and `size()` removed.
- Option C (recommended): `.length` property for types with an intrinsic length (`string`, `T[]`, `T[N]`), and `size()` for collections that compute/store it differently — but then the document must say why, and `ArrayList.size()` stays.

The worst is the current state: an announced rule and an unexplained exception.

**Effort**: S · **Breaking**: no (depends on the option). The ledger entry is §512.

---

### S-27 — `char` UTF‑32, `string` UTF‑8, lengths in two units, no iteration

**Current state.** `tour.md:187`: `char` = « a single UTF‑32 code point »; `string` = « immutable, UTF‑8, refcounted »; `.length` = code points, `.byteLength` = bytes (`types.md:129`); `for (c of s)` refused (E0517); `s.charAt` / `s.charCodeAt` / `s.byteAt` exist.

**Why it is a problem.** The model is correct (UTF‑8 for storage, code points for the API), but it is not exposed coherently: the length has two units, iteration over characters is missing, and `charAt` (code-point index) is O(n) on UTF‑8 without the doc saying so. A developer who writes `for (i of 0..s.length) { s[i] }` walks code points with a potentially quadratic access.

**Proposed target.**

```axle
for (c of s) { … }          // iteration by code point (char), O(n) total
s.length                    // code points
s.byteLength                // bytes
s.charAt(i)                 // code point at index i — documented as O(n)
s.byteAt(i)                 // byte at index i
let b : byte[] = s.bytes(); // explicit byte view
```

And document the cost of each access (the current doc does not say that `charAt` is O(n)).

**Reflection.** The real language choice is: is `string` indexable by code point (natural API, hidden cost) or by byte (honest API, painful text manipulation)? Axle chose code point for `.length` and `.charAt`, so it must accept the cost and provide `bytes()` for the other use.

**Effort**: M · **Breaking**: no. The ledger entries are §994 and §230.

---

### S-29 — `@derive(ToString)` + `.toString()`, `@derive(Eq)` + `.equals()`

**Current state.** `tour.md:142-146`: `@derive(Eq, Ord, Hashable, ToString, Clone)` synthesises implementations; `conventions.md:378-381`: `.equals(...)` remains available in addition to `==`; `.toString()` exists for primitives.

**Why it is a problem.** Three names for equality (`==`, `===`, `.equals`) and two for display (`"" + x`, `.toString()`). The developer must choose at each site, and the choice does not change the semantics (except for the class, where `.equals` is the only structural one).

**Proposed target.** Align on S‑01: `==` structural (via `@derive(Eq)`), `is` identity; `.equals()` remains the implementation, but is no longer the recommended entry point. For display, `toString()` is the only name; the interpolation `${x}` calls it implicitly.

**Reflection.** It is less a change than a doc clarification: the rule « `==` calls `equals` when it exists » removes the choice.

**Effort**: S · **Breaking**: no. The ledger entry is §1003.

---

### S-30 — `Thread` outside the prelude, `Future` inside it

**Current state — corrected after verification.** `tour.md:1465`: `Thread` is not a prelude word; `use std::concurrent::Thread;` is required (verified: `f4` → E0002 « `Thread` is not in scope »). `Future<T>` is a language type (`tour.md:232`) and is used without import (`f3`). `malloc` **left the language**: it was a lexer keyword until commit `a34e1b6db` (« `malloc` leaves the language »), so this point of the review is no longer current (the same holds for `free`, M‑12).

**Why it is a problem.** Two names of the same family (concurrency) have two statuses: `Future` is a type built by the language, `Thread` is a stdlib class that requires an import. The user sees two « magics » with two rules.

**Proposed target.** One rule: **the types built by the language are in the prelude** (`Future`, `Shared`, `Weak`, and — if it is treated as a language type — `Thread`). If `Thread` remains a stdlib class, it must be imported; then `Future` and `Thread` cannot be the same family without one of the two changing status.

**Verified: execution** (f3, f4) + **code** (`Token::Malloc` removed by `a34e1b6db`). **Effort**: S · **Breaking**: yes (for `Thread`). The ledger entry is §300.

---

## 5. Standard-library API: the asymmetries that cost every day

### A-01 — The same question has several call forms

| Question | Forms today | Problem |
|---|---|---|
| length | `s.length` (property), `xs.size()` (method) | S-26 |
| display | `println(x)`, `${x}`, `x.toString()`, `f64ToString(x)` | S-25/S-29 |
| maths | `x.sqrt()` (method), `math::pi()` (function), `math::atan2(y, x)` (function) | justified by « no constant associated with a type », but `f64::PI` would be more discoverable |
| equality | `==`, `===`, `.equals()`, `@derive(Eq)` | S-01 |
| indexing | `a[i]`, `get(i)`, `at(i)`, `set(i, v)`, `removeAt(i)` | S-18 |
| iteration | `for (i of 0..n)`, `for (v of xs)`, `Iterator` protocol, `hasNext/next` index | S-12 (resolved for ranges in 0.24.0) |
| array allocation | literal, `new T[n]`, `T[N](v)`, `ArrayList` | — |
| concurrency | `spawn f()`, `async fn`, `Thread::run`, `Thread::create` + `.run()` | three mints for three handles, two mints for `Thread` |

**Reflection.** A clean stdlib does not need absolute uniformity (a header property is not a collection method), but it must follow **a statable rule**. The proposed rule:

> A name that reads a stored state is a **property** (`.length`, `.byteLength`); a name that computes or can fail is a **method** (`size()`, `get()`). A name that depends on no receiver is a **free function** of the module (`math::pi()`). A name that constructs is `new` or `Type::new`.

Applying this rule settles S‑26, S‑25, S‑29 and part of A‑01 without debate.

---

### A-02 — `Thread::create` + `.run()` is a second mint

`Thread::run(f, args…)` starts a thread; `Thread::create(f, args…)` creates one that is not started, which one starts with `t.run()` (`tour.md:1278`). Verified at run time (`y1`, `y2`): both compile and run. Two ways to do the same thing, of which only one is needed (`run` could be `create` + `t.start()` or the reverse). **Target: a single mint** `Thread::start(f, args…)`, and a non-started `Thread::create` only if a use case justifies it (rare). The name `run` on an already-started handle is ambiguous with the static `Thread::run`.

**Verified nuance**: `Thread::run` and `t.join()` declare `! IllegalStateException`, so **the happy path forces writing `! IllegalStateException`** in the calling function (`y1`/`y2` without this `!` → E0005). A checked exception on the normal use of a handle is noise: `join` should be infallible on a valid handle, or the throw should be reserved for the double join.

**Verified: execution** (y1, y2). **Effort**: S · **Breaking**: yes (stdlib). The ledger entry is §511.

---

### A-03 — A `Future` consumed once, but `await f1; await f2;` as a statement

`await` consumes a `Future<T>` (`tour.md:1229-1233`). In statement position (`await f1;`), the return value is `void` for a `Future<void>`, but an unconsumed `Future<i32>` produces a discarded value. The language accepts `await f1; await f2;` (the examples of `conventions.md:318-327` do so), but nothing says whether the value is lost or whether it is an error.

**Proposed target.** `await` in statement position on a non-`void` `Future<T>` is an **error** (`E07xx: the result of `await` is discarded; bind it or use `_` explicitly`), or an explicit `_`. The handle remains consumed in every case.

**Effort**: S · **Breaking**: partial. No ledger entry was found for this item (flagged).

---

### A-04 — `t.timeout(ms)` is not awaitable; `await t.timeout(ms)` is a type error

`tour.md:1280-1284`: `t.timeout(ms)` waits for the handle with a deadline and returns the value directly, throwing `TimeoutException`. `await t.timeout(ms)` is a type error. It is consistent, but the name `timeout` suggests an awaitable handle (`Future`). A developer naturally writes `await t.timeout(1000)`.

**Proposed target.** Rename to `t.awaitTimeout(ms)` or `t.waitUntil(ms)` so that the verb says « I wait and I return the value ». Or accept `await t.timeout(ms)` as sugar (the double `await` being an error, accepting it breaks nothing).

**Effort**: S · **Breaking**: no. The ledger entry is §511 (`await all` and `.timeout`).

---

### A-05 — `synchronized` on a `Shared` object: the lock is the identity, not the type

`conventions.md:299-344`: `synchronized (lock) { … }` takes an object whose identity keys the runtime mutex; the common pattern is to lock on the `Shared<T>` one mutates. But nothing in the type says that an object is a lock; any object can be passed, and two different objects protect two different sections. The compiler does not detect unsynchronised accesses to a shared payload (`shared.md:296-308`).

**Why it is a problem.** The safety of shared data rests on a convention (« lock on the same object »), not on the type. A `Shared<Cache>` mutated without `synchronized` compiles and races. It is accepted (no borrow checker, unsynchronised payload), but the API could make the pattern safer to use.

**Proposed target.** A `Mutex<T>` (or `Locked<T>`) type that **owns** the data and whose access is possible only inside a block:

```axle
let cache : Mutex<Cache> = Mutex::new(Cache());
synchronized (cache) {
    cache.value = cache.value + 1;    // the only possible access to the data
}
```

The `synchronized` on a bare object remains for compatibility, but the `Mutex<T>` type makes the pattern canonical and verifiable.

**Effort**: M · **Breaking**: no (extension). No ledger entry was found by keyword (staged as §1014).

---

## 6. Low-level control: what the surface does not allow

### L-01 — Alignment above 16 not honoured; `@align` absent

`tiers/overview.md:73-109`: `malloc`, the huge tier, the `Shared` payload and arrays are aligned to 16 bytes at best; a SIMD lane that asks for 32 is placed « all the same », and **the code emits an alignment claim capped at 16**. `@layout(packed)` exists (`annotations.md`), but not `@align(N)`.

**Why it is a problem.** A type that requires a native alignment (SIMD 32/64, DMA, memory-mapped registers) cannot obtain it. The compiler emits unaligned accesses, which are correct but slow on some architectures, and cannot serve an FFI API that requires alignment. It is a real loss of low-level control.

**Proposed target.**

```axle
@align(32)
struct Vec8 { … }

let v = new align(32) Vec8(…);     // aligned allocation, dedicated allocator
```

With an aligned allocator (the runtime already does it for the arena chunks) and a matching `free`. The 16 cap disappears for the types that explicitly ask for it.

**Effort**: M · **Breaking**: no. The ledger entry is §510 (`@align` is cited there).

---

### L-02 — `@layout(packed)` exists, but no layout control outside `extern "C"`

`annotations.md`: `@layout(packed)` refuses padding in an `extern "C"` record. Outside the FFI, the field order and the padding are decided by the compiler (descending field alignment, `ffi.md:245`). A developer cannot guarantee a layout for a binary buffer (file parsing, network protocol) without going through `extern "C" struct`.

**Proposed target.** `@layout(C)` / `@layout(packed)` usable on any `struct`, with `sizeof<T>()` / `offsetof<T>(field)` in safe code. The C layout is already implemented for the FFI; it only needs to be exposed.

**Effort**: S · **Breaking**: no. The ledger entry is §510 (the `@layout` outside `extern "C"` refusal is E0751 there).

---

### L-03 — Bounds not disableable locally; wrapping arithmetic not selectable

`types.md:230-234`: indexing is bounds-checked at run time when sema does not prove the bound; elision is automatic when the proof exists. There is **no** way to write « I know this index is valid, do not test » outside an `unsafe` (and `unsafe` concerns only `ptr<T>`, not arrays). Likewise, integers **always wrap** (`tour.md:183-184`), and there is no checked operation on `+`/`*` (only `narrowChecked`, `absChecked`).

**Status (2026-11-29).** The integer intent methods are shipped: `wrappingAdd`, `checkedAdd`, `saturatingAdd` and their siblings lower to the arithmetic node that states the overflow meaning (`crates/0-base/axle_hir/src/tables/integer_intents.rs`). The probes h5/h6 below predate them. The bounds opt-out is still missing.

**Why it is a problem.** A developer who has a proof that the analysis cannot express (an index computed by a protocol invariant, a loop whose bound comes from a buffer) cannot give it to the compiler; he pays the test. Conversely, he cannot ask for a `checked_add` where the wrap is a bug.

**Proposed target.**

```axle
let v = xs[i]!;                 // or `unchecked { xs[i] }`: bound asserted by the developer
let s = a.checkedAdd(b)?;       // or `a +? b : i32 | null`
```

The first must stay **explicit and greppable** (like `unsafe`), not a compilation option. The second is a family of methods on the primitives (`checkedAdd`, `checkedMul`, `saturatingAdd`, `wrappingAdd`), with `+` staying wrapping by default (today) or checked by default (safer, slower) — to be decided.

**Reflection.** The choice « overflow wraps by default » is documented as a language choice (`tour.md:183`); it is consistent with C/Java. The gap is the **opt-in** checked, not the default. For bounds, the opt-out is more dangerous: it must be as visible as `unsafe`.

**Effort**: M · **Breaking**: no. The ledger entry is §510 (the checked arithmetic family is `E0015` there).

---

### L-04 — No inline asm, no volatile, no exposed memory barriers

`philosophy.md:111-139`: `ptr<T>` is confined; casts and dereferences are gated by `unsafe`. But there is neither `asm!`, nor volatile access, nor an exposed memory barrier (`AtomicI32` exists as a stdlib class, which covers the common case). For a language that targets the system (runtime, threads, low-level FFI), this is a limit.

**Proposed target.** An explicit `unsafe` door:

```axle
unsafe {
    asm!("rdtsc", out("eax") lo, out("edx") hi);
    let x = volatileRead(p);
    fence(Acquire);
}
```

It is not a priority for an application user, but it is necessary for the language to be able to write its own runtime and drivers. The native Rust stdlib covers these cases today — the question is whether Axle wants to remain self-sufficient.

**Effort**: L · **Breaking**: no · **Priority**: P3. The ledger entry is §510 (`asm!` and volatile are named there).

---

### L-05 — `sizeof` / `offsetof` only in the neighbourhood of `extern "C"`

`ffi.md:283-300`: `offsetof(MSG, message)` and `sizeof<MSG>()` exist, but in the context of `extern "C"` records. An ordinary Axle `struct` has no accessible `sizeof`.

**Proposed target.** `sizeof<T>()` and `offsetof<T>(field)` available for any type with a stable layout, as a constant expression. It is useful for binary buffers, serialisers, and layout assertions.

**Effort**: S · **Breaking**: no. The ledger entry is §510 (`sizeof`/`offsetof` are named there, E0752).

---

## 7. The target surface « v1 » — the contract on one page

If one applies the cards above, the surface fits in this contract. It is the target to validate before writing code.

### 7.1 Three ownership channels, and a fourth for sharing

```axle
let x : T = v;              // immutable binding
let mut x : T = v;          // reassignable binding

fn f(borrow p : T)          // read, the caller keeps (default, writable)
fn f(inout p : T)           // write visible at the caller (formerly `mut`)
fn f(own p : T)             // consume, the caller loses it (default for an owned type)
fn m(inout self)            // mutable receiver
fn m(own self)              // consumed receiver

T                            // value type / owned object
Shared<T>                    // counted handle, co-owned
Weak<T>                      // weak observer
```

Rules:

- `own` on `Shared<T>` is an **error** (M‑03); co-ownership is the behaviour of the type.
- `inout` on a value type is a true copy-in/copy-out (M‑01), hence visible.
- The move of a store is written `move` (M‑07); without `move`, a store copies or refuses.

### 7.2 An explicit control of the tier and of atomicity

```axle
let a = new Point(3, 4);             // inference
let b = new stack Point(3, 4);       // verified: error if it escapes
let c = new arena Point(3, 4);       // frame arena
let d = new heap Point(3, 4);        // owned heap, never promoted
arena { … }                          // explicit reset scope

let l = Shared::local(Node());       // verified promise: never cross-thread
let m = Shared::atomic(Node());      // forces atomicity
```

The escape analysis remains the default; the annotation is a **verified constraint**, not a wish (M‑13, X‑01).

### 7.4 One equality, one channel of absence, one channel of failure

```axle
if (a == b) { … }        // structural equality, same type, no conversion
if (a is b) { … }        // referential identity
let x = xs.get(10);      // absence: T | null
let y = read(p);         // failure: T ! IOException
panic("bug");            // bug: Never, abort
```

No more `===`, no more `@derive(Eq)` + `.equals` as the entry point, no more conversion in `==` (S‑01, S‑02, S‑18, M‑18).

### 7.5 One cleanup over four scopes, one ordering rule

```axle
let f = open(p);
defer f.close();         // block exit
drop buf;                // now
try { … } finally { … }  // try exit
try (r : T = init) { … } // Closeable
arena { … }              // arena exit
```

Order: **LIFO over all the records of the scope**. One page, one table, not four scattered paragraphs (X‑03).

### 7.6 One annotation grammar

```axle
@derive(Eq, Ord, ToString)     // positional (set)
@vectorize(width: 4)           // named `key: value`
@link(symbol: "write")         // named `key: value`
@align(32)                     // named, integer
@layout(packed)                // named, word
```

### 7.7 An expression `if`, labels, a uniform iteration

```axle
let level = if (lum > 0.5) { 7 } else { 3 };
outer: for (r of rows) { for (c of r.cells) { if (… ) { break outer; } } }
for (c of s) { … }             // char
for (i of r) { … }             // stored range
```

### 7.8 The declaration

```axle
pub static MAX : i32 = 2 * 8;      // one constant evaluator
enum Level(i8) : Area { … }        // backing in the name, `:` = supertypes
exception NotFound : AppError { … }
type UserId = i64;                 // transparent alias (or `newtype` for the nominal)
```

---

## 8. Roadmap

Three phases, as in the PDF, but with the `M`/`X` findings at the head because they are the only ones that touch correctness.

### Phase 0 — surface corrections without breaking change (1 to 2 weeks)

- **X-05**: record the latent hypothesis (globals constant today) in `reference.md`; no analysis correction while no mutable global exists.
- **S-22**: start the code catalogue (the eight E0001 → dedicated codes).
- **M-18**: add `panic : Never` (additive).
- **S-13**: add loop labels (additive).
- **S-21**: accept `key: value` for `@link` (additive).

### Phase 1 — the 0.x series (additive, non-breaking)

- **M-13**: `new stack|arena|heap T(…)`, `arena { }`.
- **M-07**: accept `move`, warn on implicit moves.
- **S-11**: `if` expression.
- **S-12**: uniform iteration (string, stored range, iterator).
- **S-16**: recursive ADTs (automatic boxing).
- **S-17**: `@derive` on struct/enum/generic.
- **S-19**: `catch` handler as a block-expression.
- **S-25 / S-26**: clean `print`/`length`/`size`.
- **M-17**: lambda captures in steps.

### Phase 2 — v1.0 (breaking, to be arbitrated)

- **M-01**: uniform `mut`/`inout` on value types.
- `own` forbidden on `Shared` (tracked in the ledger, `§484`).
- **S-01**: a single equality, `is`.
- **S-04**: a single form of parentheses (the C-style `for` is kept: decided).
- **S-05**: `->` for the return, one spacing.
- **S-07**: enum backing in the name.
- **S-09**: private default visibility everywhere.
- **S-15**: reorderable labels + parameter defaults.
- **S-23**: removal of the short module spellings.
- **S-24**: transparent alias or `newtype`.
- **S-30**: `Thread` in the prelude.
- **M-15**: the leaking getter → error.

> **Calendar note.** The PDF proposes the v1.0 window as « the only moment when these breaks are free ». It is right: each further cycle adds users to migrate. The `S` (surface) breaks should all enter the same major version, otherwise one pays N migrations.

---

## 9. What must NOT change

The foundations are good, and the proposals above do not touch them:

- **Exhaustive `match`** with or-patterns and guards — the best part of the language.
- **Opt-in `T | null`** with flow narrowing and `?.` / `??` — the right compromise between nullability and safety.
- **`! E` in the return type** — visible failure, without a separate `throws`; `!` read as « or » is readable.
- **`T | null` vs `T ! E`** — two distinct absences, a good decision.
- **`::` vs `.`** — static vs instance, never ambiguous.
- **No GC, no lifetime annotations** — the aim of the language.
- **`defer`** — the right tool for block cleanup.
- **`| null` rather than `T?`** — consistent with `!`.
- **The four tiers** — the model is good; it is the control that is missing, not the tiers.
- **`@derive`, `@vectorize`, `@unroll`, `@float`, `@heat`, `@inline`, `@layout`** — the family is coherent; only the argument grammar must unify.

---

## 10. Appendix — evidence and checks

### Verified in the repository

| Fact | File:line |
|---|---|
| `own` is consumed only as a parameter prefix | `crates/1-frontend/axle_parser/src/declarations/functions.rs:256-260` |
| Optional parentheses for `if` / `while` / `match` / `for` | `statements/if_stmt.rs:15`; `statements/loops.rs:34,249-250,276-277`; `statements/match_stmt.rs:25` |
| C-style `for` parsed | `statements/loops.rs:124` |
| `mut` on a parameter = « may write » | `.claude/docs/memory/ownership/keywords.md:24`; `.claude/docs/language/declarations.md:226` |
| `mut self` visible on a struct, `mut` parameter copied | `.claude/docs/language/classes-and-structs.md:143-149,240-248` |
| `own` on `Shared` = `Keep::Retained` | `.claude/docs/memory/tiers/shared-refcount.md:42` |
| Tier chosen by analysis, never forced | `.claude/docs/memory/tiers/overview.md:33-65`; `.claude/docs/memory/ownership/escape-analysis.md:16-71` |
| `Borrows`/`Consumes` per call site | `.claude/docs/memory/tiers/shared-refcount.md:126-135` |
| Atomicity per class, seeds `spawn`/FFI, not globals | `.claude/docs/memory/tiers/shared-refcount.md:166-174`; `docs/src/memory/shared.md:745-750` |
| The getter leak documented | `.claude/docs/memory/philosophy.md:95-109` |
| Mutable alias not rejected | `.claude/docs/memory/philosophy.md:82-90,162-167` |
| Non-catchable aborts | `docs/src/errors/error-handling.md:196-211` |
| `panicMsg : void`, no `Never` | `docs/src/errors/error-handling.md:593-616` |
| Lambda captures limited | `docs/src/language/tour.md:992-1012` |
| `@derive` on classes; `Eq` and `Hashable` also on structs and enums (2026-11-29) | `docs/src/vectorisation/annotations.md` (the annotations table); `tour.md:1450-1453`; `expressions-and-control-flow.md:50` |
| Recursive enum payload refused | `.claude/docs/language/enums-and-matching.md:63-76` |
| No transparent alias | `.claude/docs/language/types.md:361-372` |
| Fields aligned to 16 at most, `@layout(packed)` | `.claude/docs/memory/tiers/overview.md:73-109`; `annotations.md` |
| `sizeof`/`offsetof` require a promised layout (`extern "C"`) | `docs/src/interop/ffi.md:283-300`; run z1/z2 |
| `synchronized` on object identity | `docs/src/language/conventions.md:299-354` |

### 10.2 Verified at run time (binary `target/debug/axle` 0.19.0-dev, f46f889)

These probe results are the record of that build. They are kept as evidence; the current state of each finding is in the Limits table and in the body.

| Probe | Program | Measured result | Card |
|---|---|---|---|
| t3 | `shiftParam(mut p : Point)`, `r.bump()`, `shiftClass(mut b : Box)` | `p.x=1` (copy), `r.x=2` (visible), `c.x=11` (visible) | M-01 |
| t4 | `let b = new Box(1); b.bump();` (+ struct) | compiles, runs, exit 4 (both mutations happened) | M-20 |
| t5 | `let b = new Box(1); b.x = 99;` | E0004 | M-20 |
| gl1 | `static G : Shared<C> = share new C()` | E0720 — no mutable global, so X‑05 latent | X-05 |
| d1 | struct field read from another class | compiles | S-09 |
| d2 | `enum Expr { Add(Expr, Expr) }` | E0001 | S-16 |
| d3 | `@derive(Eq)` on `struct` | E0012 | S-17 |
| d4 | getter `return self.buf` | compiles, runs | M-15 |
| d5 | `type UserId = i64; let n : i64 = u;` | E0001 (distinct type) | S-24 |
| e1-e3 | `==` struct / `==` class / `===` string | E0761 / addresses / content | S-01 |
| v1/v2 | store `h.w = mine` (buffer) / `h.s = mine` (string) | E0501 / compiles and runs | M-07 |
| v3 | **class** default `cap : i32 = 2 * 8` | compiles | S-10 |
| v4 | `@derive(Eq)` on a generic class | PARSE « not supported … yet » | S-17 |
| c1/c2 | `for (c of s)` / `for (i of r)`, `r` a variable | E0517 / E0517 | S-12 |
| z3/z4 | `for (x of it)` with `hasNext`/`next`, with and without `: Iterator<i32>` | compiles and runs (exit 0) | S-12 |
| c3/c3b | `for (let i = 0; …)` / `let mut i; for (i = 0; …)` | E0004 (immutable init) / compiles and runs | S-04 |
| fmt1/fmt2 | `axle fmt` on `if cond` / `for i of` | rewritten to `if (cond)` / `for (i of)` | S-04 |
| c4/c5/c6 | `if cond` without parentheses / `i64 == i32` / `string ==` | compiles / compiles (`==` converts) / content | S-04, S-02 |
| g1 | `fn f() -> i32` | PARSE | S-05 |
| g2/g3 | reordered named argument / default parameter | E0745 / PARSE | S-15 |
| g4/g5 | lambda capturing a `struct` / `self` | E0731 / E0700 | M-17 |
| g6 | `use std::math;` | compiles (short spelling) | S-23 |
| h2 | `catch e { println(…); }` without a value | E0001 | S-19 |
| h3 | `print`, `println`, `a.length` | compiles and runs | S-25, S-26 |
| h4 | `await t;` on `Future<i32>` | compiles (result discarded) | A-03 |
| h5/h6 | `n.checkedAdd(1)` / `n.wrappingAdd(3)` | E0015 (nonexistent) | L-03 |
| i1 | `@link(symbol: "write")` | PARSE | S-21 |
| i2 | `@align(32)` | E0011 | L-01 |
| j1 | `spawn` + `Shared` | IR: 4 `atomicrmw` + 3 fences | X-01 |
| i4 | local `Shared`, no spawn | IR: 0 `atomicrmw` | X-01 |
| k1-k3 | `s.length`, `t.timeout(ms)`, `await t.timeout(ms)` | compiles / compiles / E0001 + E0728 | S-26, A-04 |
| k5 | `@layout(packed)` + `sizeof<H>()` | compiles, exit 0 | L-02, L-05 |
| r1 | `1.0 / x` with `x = 0.0` | abort « float division: divisor is zero », exit 1 | S-03 |
| r2 | `enum Level : i8, Area` | parses, E0026 (missing method) — the list mixes backing and trait | S-07 |
| r3 | `throw new NF("x")` | E0001 « redundant `new` in throw position » | S-08 |
| r4/r5 | `const MAX = 2 * 8` / struct default `= 2 * 8` | E0720 / compiles | S-10 |
| r6 | `xs[i]!` | PARSE (no bound opt-out) | L-03 |
| r7 | `asm!` | PARSE (nonexistent) | L-04 |
| r8 | `outer: for … break outer;` | PARSE | S-13 |
| f1 | `let x = if …` | PARSE | S-11 |
| f2 | `` `hi ${n}` `` | compiles, prints `hi 42` | S-14 |
| f3/f4 | `Future` / `Thread` without import | compiles / E0002 | S-30 |
| y1/y2 | `Thread::run` + `join` / `Thread::create` + `run` + `join` | compile and run with `! IllegalStateException`; E0005 without | A-02 |

### 10.3 What remains `Doc` (read, not re-run)

| Fact | Why not re-run |
|---|---|
| The getter `return self.buf` **leaks** in effect (M-15) | it compiles (d4); measuring the leak needs a profiler or ASAN, not available here |
| `Borrows`/`Consumes` changes the inc/dec emitted (M-16) | the analysis is read in the code (`param_rc_convention.rs`); the IR variation according to the call sites was not measured |
| `refcount_pair_is_net_zero` (X-06) | behaviour read in `shared-refcount.md`; no IR op counter measured |
| `char` UTF-32 / O(n) cost of `charAt` (S-27) | read from `types.md:129,187`; not measured |
| `@derive` on a generic class (S-17) | `tour.md:1451`; not re-run |
| The effective alignment of a `Shared` allocation (L-01) | constants read (`MAX_CLAIMABLE_ALIGN = 16`); no binary observation |

### 10.4 What the PDF does not cover and this review adds

1. **`mut` on a struct parameter copies** (M‑01): the PDF says « mut has three contracts » without seeing that one of them does nothing.
2. **The type-directed move at a store** (M‑07): absent from the PDF, and it is the most documented source of UAF in the repository.
3. **The tier that cannot be forced** (M‑13): absent from the PDF, it is the main loss of low-level control.
4. **The `Borrows`/`Consumes` inference** (M‑16): absent, it is the determinism of performance.
5. **The atomicity analysis blind to globals** (X‑05): absent from the PDF; reclassified as a latent hypothesis after verification (no mutable global exists).
6. **`let` bypassed by `mut self`** (M‑20): the behaviour is the capability model (the method carries the permission); it is the sentence of the tour « the only spelling that allows writes » that is false.

### Points left open (to be settled by the author of the language)

- Does `mut` remain the word of the parameter (recommended M‑01 option), or does it become `inout` (cleaner, more breaking)?
- Is the explicit move (`move`) a v1 objective, or a gradual deprecation?
- `Mutex<T>` (A‑05): should the language own the lock, or stay on `synchronized` + convention?
- `asm!` / volatile (L‑04): does Axle want to write its runtime in Axle one day? If not, these doors are useless.

---

## 11. Conclusion

The surface of Axle does not have a problem of missing features: it has a problem of **implicit contracts**. The three questions that come back in every card are always the same:

1. **Who owns this value?** — today the answer depends on the type (`Shared`, `string`, buffer), on the site (`store` vs call), and on a global analysis (`Borrows`, tier). It must be readable on the line: one word per contract (M‑01…M‑07).
2. **Where does this value live?** — today the answer is a non-forceable escape analysis, not auditable at reading. It must be « inferred by default, forceable and verified » (M‑13, X‑01).
3. **What happens if it fails?** — today, four channels for bounds, two for absence, three for abort. It must be « one intention, one channel » (S‑18, S‑01, M‑18).

The 26 findings of the PDF are real and deserve the roadmap it proposes. This review adds the missing layer: the **memory kernel**, the **global analyses**, and the **dead syntaxes** — that is to say the places where the cleanliness of the surface will not suffice, because the problem is behind the line, in what the compiler infers without saying so.

The success criterion is simple: a line of Axle must be explainable to a developer coming from TypeScript **without opening the documentation**, and a `.axle` file must produce the same binary and the same performance whatever the other files of the project. Today, neither is true.

## Limits / Uncabled

| Item | State | Where it would plug in | Ledger |
|---|---|---|---|
| M-07 implicit move at a store (type-directed; `move` keyword) | Not started | HIR move classification, `transitions.md` rules | §507 |
| M-08 `own self` refused on `Shared<T>` (hint to be made executable) | Not finished | the E0504 hint; `unshare` path | §484 |
| M-13 forced tier (`new stack\|arena\|heap`, `arena { }`) | Not started | parser (`expressions/alloc.rs`), the escape pass short-circuit | §484, §668 |
| M-15 getter leaking an owned field (E0519 proposal) | Not started | flow checks on `return` of a field | §509 |
| M-16 `Borrows`/`Consumes` written, not inferred | Not started | `param_rc_convention.rs`, the parameter syntax | §508 |
| M-17 lambda captures (steps 1 to 5) | Not started | lambda capture model | §3.5 |
| M-18 `Never` type, `panic : Never` | Not started | the type system and the builtins | §497, §472 |
| M-19 `mut` is not exclusive (documentation option A or `unique` option B) | Not started | parameter prefixes; the docs | §1007 |
| X-01 `Shared::local` / `Shared::atomic` (verified per handle) | Not started | thread-locality analysis, `Shared` constructors | §487 |
| X-02 `allocation_ctor_args` stamped before `ctor_inline` | Not finished | `moved_out.rs`, `ctor_inline` | §507 |
| X-03 cleanup surface: one table, one ordering rule | Not started | the four cleanup mechanisms | §1012 |
| X-04 one OOM policy for every tier | Not started | the runtime allocators | §1013 |
| X-05 latent hypothesis of globals (record in the reference) | Not finished | `reference.md` (the hypothesis), the atomicity analysis (the trigger) | §487 |
| X-06 elision that does not depend on future reads | Not started | `refcount_pair_is_net_zero` | §508 |
| S-01 one structural equality, `is` for identity; aggregates (E0761) | Not finished | `hir_builder/expr/binary/cmp.rs` | §582, §1003 |
| S-04 one spelling of control heads; the C-style `for` | Not started | the parser (`statements/`) and the formatter | §1005 |
| S-05 `->` for the return type; one spacing rule | Not started | parser, formatter | §1005 |
| S-07 enum backing out of the supertype list | Not started | `declarations/structs/` | §1005 |
| S-10 one constant evaluator (`hir_builder/passes/global_const_eval.rs`, `hir_builder/type_def/field_default.rs`) | Not finished | struct and class defaults still outside `eval_const_expr` | §38 |
| S-11 `if` as an expression | Not started | parser expression forms, the HIR | §71 |
| S-12 iteration over a string and over a nullable | Not finished (ranges shipped in 0.24.0) | `for…of` lowering | §230 |
| S-13 loop labels | Not started | `StatementKind::Break`, HIR, LLVM labels | §251 |
| S-14 one interpolated literal; backtick as raw text | Not started | the lexer (`axle_lexer/src/token.rs`) | §472 |
| S-15 reorderable labels and parameter defaults | Not started | call argument lowering | §253 |
| S-16 recursive ADTs (automatic boxing) | Not started | enum layout, `DropEnumPayload` | §78 |
| S-17 `@derive` on structs and enums beyond `Eq`/`Hashable`, and on generic classes | Not finished | the derive rules (`parser/src/declarations/derive/`) | §1003 |
| S-18 one channel per intention for out-of-bounds | Not started | stdlib collections | §1004 |
| S-19 `catch` handler as a block-expression | Not started | expression parser | §1005 |
| S-20 `panic(msg) : Never` | Not started | builtins, the type system | §497 |
| S-21 one annotation argument grammar | Not started | annotation parser | §1005 |
| S-22 one code per diagnostic | Not started | `error/code.rs`, `error/msg/` | §1009 |
| S-23 full path only for `use` | Not started | `use` resolution | §254 |
| S-24 transparent alias or `newtype` | Not started | type alias lowering | §513 |
| S-25 one entry point for console writes | Not started | prelude and `Console` | §1010 |
| S-26 `.length` property against `size()` method | Not started | builtin properties, collections | §512 |
| S-27 string iteration by code point; cost documentation | Not started | `builtin_properties.rs`, stdlib text | §994, §230 |
| S-29 `==` calls `equals` when derived; one display name | Not started | derive and interpolation | §1003 |
| S-30 `Thread` in the prelude | Not started | `prelude.toml` | §300 |
| L-01 `@align(N)` and aligned allocation above 16 | Not started | annotations, the allocator | §510 |
| L-02 `@layout` outside `extern "C"` | Not started | layout of ordinary structs | §510 |
| L-03 local bounds opt-out | Not started | indexing | §510 |
| L-04 inline asm, volatile, memory barriers | Not started | `unsafe` door | §510 |
| L-05 `sizeof`/`offsetof` for any stable layout | Not started | constant expressions | §510 |
| A-01 one statable rule for property, method, function, constructor | Not started | stdlib surface | §998 |
| A-02 a single thread mint; `join` infallible on a valid handle | Not started | `Thread` (`concurrent/`) | §511 |
| A-03 `await` in statement position discards a result | Not finished (no ledger entry for the statement form) | `await` checking | none (flagged) |
| A-04 `await t.timeout(ms)` or a renamed verb | Not started | `Future` and `timeout` | §511 |
| A-05 `Mutex<T>` owning its data; `synchronized` identity rule | Not started | concurrency lowering, stdlib | §1014 |

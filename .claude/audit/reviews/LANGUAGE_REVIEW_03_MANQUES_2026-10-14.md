# 03 — What is missing, by daily cost

> Last review: 2026-11-29

Nineteen gaps, ranked from the most costly to the least costly **in the life of a developer who writes Axle**, not by implementation difficulty. (Number 19 was added afterwards and numbered apart so as not to move the others — it is read together with number 1, not after number 18.) Each carries:

- **today** — what one really writes (often noted in smalt);
- **expected** — what a TS/Kotlin/Rust developer writes without thinking;
- **blocker** — the precise mechanism that prevents it, when it is known (the internal ledger names most of them);
- **verdict** — real gap / assumed arbitration / to revisit.

A final line of each entry says what is **not** a gap, when the temptation exists.

---

## 2. Blocks do not carry a value

**Today:**

```axle
let label : string;
if (ok) { label = "yes"; } else { label = "no"; }

let h : i64;
unsafe { h = openNative(); }           // `unsafe { … }` is not an expression
```

**Expected:**

```axle
let label = if (ok) { "yes" } else { "no" };
let h = unsafe { openNative() };
```

**Blocker**: `[§71]` — the grammar has **no value-carrying block**. `Token::Unsafe` is handled only in `parse_statement`, so `let h = unsafe { … };` is *unexpected 'unsafe' in expression position*. There is no `unsafe fn` either. And the blocker is not the parser: a *tail-store* transfers ownership, and `drop_insertion` does not have the shape for it.

**Verdict: a real gap, and the most surprising one for a newcomer from TS/Kotlin/Rust.** The ternary `?:` covers the scalar and nothing else — no block, no several statements, no free `match`. The ledger honestly notes that the scope is decided together: `unsafe` alone leaves a grammar asymmetry to explain forever; `if`/`match`/`unsafe` together is coherent and touches the insertion of destructors.

---

## 3. Closure captures are tiny

**Today:**

```axle
let add = (x : i32, y : i32) => x + y;        // OK — captures nothing
fn make_adder(n : i32) : (i32) => i32 {
    return (x : i32) => x + n;                // OK — captures a scalar by value
}
```

**Refused** (each with its code):

| Form | Code |
|---|---|
| capturing an owning / non-scalar value | E0731 |
| writing into a capture | E0733 |
| a capturing closure that enters `spawn`, or lives across an `await` | E0734 |
| `async (params) => body` | E0700 |
| a closure that refers to `self` | E0700 |
| a nested capturing closure | E0700 |

**Expected:** capture an object, and mutate it.

**Blocker**: the capture is **by value**, in an environment `{ code, env }` whose lifetime is that of the creating frame. A capture by reference would require a leak analysis of the environment; a capture by move would require ownership of the captured object.

**Verdict: a real gap, and the largest divergence from TypeScript** after iteration. The cascade is heavy: **`spawn` takes a *function call*, never a block, and refuses any capturing closure** — so real parallelism is done with free functions + a `Shared<T>` argument. smalt documents it as a *choice* (with a nice argument about the readability of the stop/join/close order), but the pattern `Thread::run(f, args…)` that accepts only a **function name** is a constraint, not a preference.

Note: a **non-capturing** lambda is lifted to a top-level function (so `cmp` can degrade into a thin C pointer), and a capture of `Shared<T>` is co-ownership with balanced refcount. What works, works well.

---

## 4. No operator overloading

**Today** (smalt `math/`):

```axle
let v = a.plus(b).scaled(2.0);
let d = v.dot(w);
let n = e.cross(f).normalized();
```

**Expected:** `let v = (a + b) * 2.0;`

**Blocker**: `[§77]` (🔴) — no `operator` keyword, and above all **blocked by `[§5.12]`: overload resolution detects no ambiguity**. Delivering overloading on top would make calls silently mis-resolved, which is strictly worse than the absence. The ledger also names the two candidate forms: by trait (consistent with the existing structural conformance) or an `operator +` member reserved for value `struct`s (minimal scope, opt-in).

**Verdict: a real gap, and the only one on this list that is *blocked by another workstream*.** It is also the one that would bring the language closest to its promise of comfort, because it touches the most frequent line of a game or a renderer.

**Undocumented indirect consequence**: smalt has **two representations of `Color`** — a `struct` and a set of packed integer statics — « rather than a single type one could use arithmetically in both cases ». The absence of overloading is therefore paid in type duplication.

---

## 5. No loop label

**Today:** leaving a double loop requires a sentinel boolean:

```axle
let found : bool = false;
for (i of 0..rows) {
    if (found) { break; }
    for (j of 0..cols) {
        if (grid[i][j] == target) { found = true; break; }
    }
}
```

**Expected:** `outer: for (…) { for (…) { break outer; } }`

**Blocker**: verified, `StatementKind::Break` **carries no label** (`crates/0-base/axle_ast/src/statement.rs`). The doc states it without deploring it (« nested loops are swallowed by the inner-most »).

**Verdict: a real gap, and the cheapest fix of the whole review.** One field in the AST, one in the HIR, one LLVM label per labelled loop.

---

## 7. No tuple pattern, no float pattern

**Today:**

```axle
let (w, h) = clientSize();
match w { … }                     // one must destructure before matching
```

**Expected:** `match clientSize() { (0, _) => …, (w, h) => … }`

**Blocker**: `[§112]` — `axle_ast::pattern::Pattern` has seven forms and neither a product of N fields nor a float belongs to them; both fall to `HirPattern::Unsupported`. The blocker for the **float** is honest and serious (`-0.0 == 0.0` is true, `NaN == NaN` is false, and the stdlib decides in two incompatible ways). That of the **tuple** is the exhaustiveness of a product with labels, which is not local (there is no « product » counterpart to `missing_enum_variants`).

**Verdict: the tuple is a real gap; the float is an arbitration to settle, and the current error message names the wrong cause** (`NON_LITERAL_EXPR`).

---

## 8. No total `match` on a class hierarchy

**Blocker**: `[§5.6]` — there is no `sealed`, and `match_expr` declines exhaustiveness over a class. It would need RTTI + an analysis of closure of the sealed set.

**Verdict: a real gap, but mitigated**: the language pushes towards `enum` (inline unions, verified exhaustiveness), so normal use does not hit it. The painful case is smalt's: `EventKind` is an `enum` and `Event` is a **flat struct** with a `kind` field, precisely because every producer builds « one event per OS message with a shared prefix ». The pattern is justified in the code (a decoding table reads better than a constructor per variant), but exhaustiveness is lost: **nothing checks that the decoding table covers every `EventKind`**.

---

## 9. `ptr<T>` is not first-class

**Today** (smalt `kernel/raw`):

```axle
unsafe { return (*(p as ptr<Msg>)).message; }    // no `p.message`
```

**Blocker**: `[§70]` — `HirType::peel_class_id` stops at `HirType::Ptr`, so `p.field` is **E0016** and `(*p).field` is mandatory; and `hir_builder/expr/binary/arith.rs` has no `HirType::Ptr` arm, so **`p + n` is E0001** (whereas `p[i]` works, for reading **and** writing).

**Verdict: a real gap, but with a real safeguard to preserve**: the ledger notes that removing `p.field` as sugar would remove the property « every dereference is visible ». It proposes `p.offset(n)` / `p.byteOffset(n)` — the name carries the unit — which is the right answer.

---

## 10. No unions — a `enum` with payload cannot carry another

**Blocker**: `[§78]` (🔴) — the tagged union is **inline**, sized to the largest variant, so a recursive payload has no size. Three named outcomes: indirection for the nested case (a `malloc` where the model promises the inline), stay refused but say it better (a dedicated code that names the workaround `Shared<Inner>`, already admitted), or a recursive inline union with a depth ceiling.

**Verdict: a real gap but rarely touched.** The payload already accepts a scalar, an `enum` **without payload**, `string`, an owning object, `Shared`/`Weak`, a dynamic array. So `Event::KeyDown(Scancode, bool)` would be **writable today**; smalt chose the flat struct for other reasons. To be handled last, except that **the absence of a good message already costs**: the code says *« a tuple, vector, or payload-bearing `enum` is not »* while the real limit is the **inline sizing**.

---

## 11. No function overloading

**Today:**

```axle
platform.open(WindowDesc { title: "game", w: 1280, h: 720, resizable: true })
```

**Expected:** `platform.open("game", 1280, 720)` and an overload for the rest.

**Blocker**: same root as operator overloading (`[§5.12]`, no ambiguity detection). No `DefaultValue` exists on `Parameter`.

**Verdict: arbitration** — the *options record* pattern is good, reads well, and grows without breaking callers (defaults per field + `..base`). The cost is real but bounded.

---

## 12. No `assert`, and the hard abort goes through an FFI module

See [`02-nomenclature-et-chemins.md#paths-to-shorten`](LANGUAGE_REVIEW_02_NOMENCLATURE_2026-10-14.md#paths-to-shorten). `[§73]` also notes that there is **no** compile-time assertion (`static_assert`), whereas `sizeof`/`offsetof` are already AST nodes and `int_eval` already evaluates integers — the substrate is there.

**Verdict: a real gap, cheap, and double** (runtime + compile-time).

---

## 13. No mutable globals

**Blocker**: `[§38]` — a `static` field is materialised at the use site, so it is a **constant**, and `Class::MAX = 7` has no form. There is also no `HirLValue::Global`: the AST **cannot write** to a global.

**Consequence, and it is the interesting point:** this absence is not neutral, it **forces the stdlib to stay native**. `std::sys::getProperty` / `setProperty` (the process-wide property table) is described in the doc as *« the one member of this group that stays native: it is process-wide mutable state, and Axle has no module-level `mut` »*. Likewise for any hidden table. So the lack of mutable globals **blocks part of the native → Axle migration**.

**Verdict: an assumed arbitration, but its cost is hidden.** The ledger nevertheless measures the work: `HirGlobal` gains `mutable: bool`, `HirLValue` gains `Global(GlobalId)` (4 exhaustiveness sites), codegen defines the addressable global — **and two traps** identified: `licm::invariance` considers a global read as invariant (so a silent miscompile if it is made mutable), and `get_or_create_internal_global` yields a global **per module** (so two codegen units would read and write two memories, in valid IR). It is a precisely bounded workstream.

---

## 14. `T | null` refused on a `struct` that owns a resource

**Blocker**: `[§21.8]` — the tagged representation `{ present, value }` is reserved for **inert** value types (`is_inert_value_type`). A `struct` that carries a `string`, an object, a `Shared`/`Weak` or an array is refused by `hir_checks::nullable_repr`, with a message that **names the reason** — and that is what makes the refusal acceptable. The blocker is conditional teardown: `drop_insertion` does not emit « release if the flag is true ».

**Verdict: a real gap, but the diagnostic is good.** The fix fits in one function on the day conditional teardown exists.

---

## 15. Trait-typed values are not fat pointers

`dyn` is no longer written: the parser refuses `dyn Trait` (`ERR_DYN_IS_RETIRED`), and a trait name is the type of any value implementing it. The misleading marker is gone.

Heterogeneity works without a fat pointer: `Mob[]` with different concrete types **compiles** — the dispatch goes through the RTTI header of each object, and `is` + `as` gives the concrete view (`if (m is Flies) { (m as Flies).flee(); }`).

**Verdict**: the fat-pointer representation of trait-typed values is design-only (`north-star.md`, the limits table). That workstream remains open.

---

## 16. No `pub(dir)` / `pub(port)`

**Blocker**: `[§79]` — and the ledger notes that it is not an addition but a **reversal**: `overview/ports.md` explicitly places the invariant « no portable file names a port » on the library side, with its argument. The intermediate output proposed — an `axle ports --check` that verifies the property without new syntax — contradicts nothing and can be delivered on its own.

**Verdict: a minor gap.** smalt holds this invariant with its own `tools/check_seam.sh` + `--selftest` (which plants the violation and checks that the check fails). It is exactly the kind of rule a compiler should hold itself, but the library copes well.

---

## 17. Concurrency and async IO: the hole is precise

What **works**: `spawn` → `Future<T>` + `await`, `async fn` → `Future<T>` + `await`, `Thread` + `.join()`, `Async::sleep`, `t.timeout(ms)`, `Async::all(futures)`, the channels/locks/atomics/latches of `std::concurrent`, and the asynchronous **network** IO (`Socket.connectAsync/readAsync/writeAsync`, `ServerSocket.acceptAsync`, `dnsResolveAsync`).

What is **missing**, and it is named:

- **Files have no asynchronous spelling** — `FileInputStream.readAsync` / `FileOutputStream.writeAsync` have **never been written** (neither the `.axle` method nor the shim). A program that must read 200 files cannot overlap them. It is the most concrete gap of this entry.
- **`HttpClient::getAsync` is written in Axle and does a `spawn`** — so it works, but by composition, not by a real asynchronous IO path.
- **Polymorphic `BufferedInputStream` / `BufferedOutputStream`** do not exist: blocked on the codegen of trait-typed fields (`own` / `shared` parse but do not lower). The current text wrappers are **file-only**, which is a design limit visible in the API (`BufferedReader(input : FileInputStream)`).
- **`AtomicReference<T>`** is missing (blocked on generics).
- **A `Thread` that is not joined keeps its registry slot forever** ([`§130`]).

**Verdict: a real gap but well bounded.** The two-backing model is good; it is the catalogue of operations that is incomplete, and the most visible hole is the file.

---

## 18. Unsigned types have an incomplete surface

The *receiver gate* admits the four unsigned widths (`min` / `max` / `toHex` / `toBin` / `toString`), and unsigned values render by base (`__u8ToHex` … `__u64ToBin`, shared formatters in `axle/text/boxing.axle`). What is still missing ([`§20`]):

- **Parsing by base is signed only**: `parseI32Base` / `parseI64Base` in `axle/text/boxing.axle` have no unsigned variant, and the unsigned parser takes decimal text.

**Verdict: a real gap, and the most irritating of the four points.** Unsigned types, which are *the* type of bit work, have the poorest surface in the language.

---

## 19. A collection cannot own its elements — and it is **high** on the list

> Numbered last so as not to renumber the previous ones; **to be treated together with number 1**, not after number 18. It is a major gap, and I had under-weighted it.

**Today**, verified by running the compiler:

```axle
class Job { n : i32; constructor(n : i32) { self.n = n; } drop() { } }
let jobs : ArrayList<Job> = new ArrayList<Job>();
```

```
[E0604] generic collection element `Job*` must be a value or primitive type
Help: storing owned/heap-class elements in a generic collection is not yet
      supported — use a value/primitive element type.
```

So one needs `ArrayList<Shared<Job>>` + `share new Job(…)`: sharing by reference count becomes the **only** way to put an object into a collection, whereas that is precisely what `Shared<T>` is supposed not to be (an explicit choice of sharing, not the condition of entry).

**What is NOT at fault**, and it must be said because the confusion circulates: **a `string[]` returned from a function compiles** (`fn parts() : string[] { return ["a", "b"]; }` — verified). The reason `Pattern::split` returns a `string` joined by `\n` is therefore not a language limit on arrays of owning elements: it is an **`extern "C"` binding** (`regex.axle`), and an array of strings does not cross the ABI.

**Blocker**: the per-element *reclaim* machinery. The ledger already tracks it — `§3.2` (what blocks pure-Axle collections), `§81` (collections that own a class element « close as one block »), and `.claude/audit/proposals/memory/owned-collections.md`. So this is not an unknown gap, it is an **under-weighted** gap: `Shared<T>` was delivered as the answer, and the answer became the only route.

**Verdict: a real gap, and it touches the `enum`/collection layer** — hence the core of « modelling data », where the language is best elsewhere.

---

## What is **not** a gap (and must not be « corrected »)

- **No implicit `null`, no `Option<T>`**: `T | null` + `?.` + `??` + narrowing is lighter, and primitives are non-null by default.
- **No multiple inheritance of classes**, only of traits.
- **No GC, no manual `free`.**
- **No `interface`** (it is `trait`), no `extends`/`implements` (it is `:`), no `arrow function` (it is `=>`), no `this` (it is `self`). The five decisions are coherent and documented in `north-star.md` — the language has **one** word per concept where TS has three.
- **No ASI**: the `;` is mandatory. Coherent, predictable, and it surprises no one coming from TS.
- **No `switch`**: `match` does the three jobs (branching, testing, destructuring) and checks exhaustiveness.
- **Shadowing** is allowed (`let x = 1; let x = "s";`), which Rust allows and Java refuses. Nothing to say.

## Limits / Uncabled

| Item | State | Where it would plug in | Ledger |
|---|---|---|---|
| §2 Value-carrying blocks (`if`, `unsafe`, `match` as expressions) | Not started | expression forms of the parser, then `drop_insertion` (tail-store) | §71 |
| §3 Closure captures beyond scalars and `Shared<T>` | Not started | lambda capture model | §3.5 |
| §4 Operator overloading, after ambiguity detection | Not started | operator typing and overload resolution | §77, §5.12 |
| §5 Loop labels | Not started | `crates/0-base/axle_ast/src/statement.rs` (`StatementKind::Break`), the HIR, LLVM labels | §251 |
| §7 Tuple and float patterns | Not started | `axle_ast` pattern model, `HirPattern::Unsupported` | §112 |
| §8 Total `match` on a class hierarchy (`sealed`) | Not started | RTTI and the closure analysis of the sealed set | §5.6 |
| §9 `ptr<T>` first-class (`p.field`, `p + n`) | Not started | `HirType::peel_class_id`, arithmetic on `Ptr` | §70 |
| §10 Unions and recursive enum payloads | Not started | enum layout (inline union sizing) | §78 |
| §11 Function overloading and default parameter values | Not started | `Parameter` (no `DefaultValue`), overload resolution | §5.12 |
| §12 Compile-time assertion; runtime `assert` | Not started | `sizeof` / `offsetof` nodes, `int_eval`; the runtime abort outside `ffi` | §73, §497 |
| §13 Mutable globals | Not started | `HirGlobal` (`mutable`), `HirLValue::Global` | §38 |
| §14 Nullable `struct` owning a resource | Not started | `hir_checks::nullable_repr`, conditional teardown in `drop_insertion` | §21.8 |
| §15 Fat-pointer representation of trait-typed values | Not started | trait-typed value layout (RTTI dispatch today) | §498 |
| §16 `pub(dir)` / `pub(port)` | Not started | visibility rules, `overview/ports.md` | §79 |
| §17 Asynchronous file IO, polymorphic buffered wrappers, `AtomicReference<T>`, unjoined `Thread` slot | Not started | stdlib `io` and `concurrent` | §130 |
| §18 Unsigned parsing by base | Not started | `axle/text/boxing.axle` (`parseI32Base` / `parseI64Base`) | §20 |
| §19 Collections that own their elements | Not started | `owned-collections.md` (steps 1 to 6) | §3.2, §81 |

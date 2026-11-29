# Axle v0.23 — Full syntax review and proposed remedies

> Last review: 2026-11-29

> Critical review of the *Language tour* and the related pages of `doc.axle-lang.dev`
> (v0.23.0). Goal: identify what is inconsistent, overloaded or ergonomically poor in
> the syntax, weigh each point against C++ and Rust, and propose a cleaner, coherent
> surface. Reasoning format: each anomaly follows the pattern
> **Finding → Why it hurts → C++/Rust benchmark → Remedy (before/after)**.

## Verification against the code (2026-11-23)

The review starts from the public documentation alone. Each claim was checked in the
parser, sema, the stdlib and the samples. **Status: D1 decided (below), D2–D14 open.**

### D1 — decided on 2026-11-23

Two axes, two words. `let` / `var` say only whether a name is **reassignable** (the
equivalent of `const` / `let` in TypeScript); `mut` says only **mutability through a
call**, on a parameter or a receiver.

| Rule | Before | After |
|---|---|---|
| reassignable binding | `let mut x` | `var x`; `let mut` = parse error that names `var` |
| write the contents of a `let` (field, element, `*p`, `mut self`, passing to a `mut`) | E0004 for assignment, accepted for a call | accepted everywhere |
| reassign a `let` | E0004 | E0004 |
| reassign a parameter (any prefix) | accepted | E0004; copy into a local with its own name, `var left = n;` |
| a local that takes a parameter's name (`var n = n;`) | accepted | E0003 |
| `mut` on a number, `bool`, `char`, `string` | accepted, no effect | E0797 |

Ruled out along the way: freezing the contents under `let` (options A/C of 3.1: a `var`
alias already wrote through it, and every filled collection would have needed `var`);
`var` on a parameter (Swift removed it, SE-0003); `let`/`const` (already refused in
[`surface-refusals-2026-11.md`](surface-refusals-2026-11.md), and `const` is the
compile-time constant).

| Point | Verdict | Proof |
|---|---|---|
| 3.1 local `const` refused | **confirmed** | `statements/mod.rs` → `ERR_CONST_LOCAL_IS_LET` |
| 3.2 untyped `:` list (class, trait, enum backing type + traits), E0033 | **confirmed** | `declarations/structs/{mod,trait_decl,enum_decl}.rs` ; `compile_fail/oop/multiple_base_classes.axle` |
| 3.3 `impl T : Trait { arm => … }` in the trait body; E0780/E0783/E0784 | **confirmed** | `trait_decl.rs` (contextual `impl`) ; `hir_builder/type_def/trait_impl.rs` |
| 3.3 structural conformance, E0606 on defaults | **confirmed** | `stdlib_class/instantiate/bounds.rs` (`graft_structural_impl`) |
| 3.3 `r : Reader` ≡ `r : dyn Reader` | **partial** | same behaviour, but `dyn` is carried in the AST (`is_dyn`) |
| **3.4 leak 1 — a bare class/array parameter silently writes the caller** | **FALSE** | E0283 already covers every `Borrowed` parameter: `hir_checks/ownership/receiver_mut.rs` ; `compile_fail/ownership/readonly_{class_param_field_write,array_param_element_write}.axle`. **D6 (first half) is already built**; the conclusion "if only one thing: D6" falls |
| 3.5 `get`→`T \| null`, `set`→`bool`, `removeAt`→checked throw | **confirmed** | `collections/arraylist.axle` ; and also: the `List` trait declares other signatures (`!`, `set : T`) that `ArrayList` does not implement nominally |
| 3.6 `===` (E0772), `==` that converts, E0761 on aggregates, `@derive` on a struct = E0012 | **confirmed** | `hir_builder/expr/binary/cmp.rs` ; `compile_fail/operators/*_has_no_lowering.axle` ; `compile_fail/annotations/derive_on_a_struct.axle` |
| 3.7 two protocols; E0517 (string, range in a variable, iterator by trait); E0754 | **confirmed** | `collections/collections.axle` ; `compile_fail/loops/for_of_*.axle` ; no sample for the string |
| 3.8 `if` statement, ternary | **confirmed** | `axle_ast/src/statement.rs` ; `expressions/infix.rs` |
| 3.8 a `match` arm written as a block returns no value | **FALSE** | `hir_builder/expr/ctrl/match_expr/mod.rs`: a block with a tail value yields its value (no sample freezes this either way) |
| 3.9 `"…"` and `` `…` `` → same token, interpolation | **confirmed** | `axle_lexer/src/token.rs` ; `axle_lexer/tests/literals.rs` |
| **3.10 `ArrayList<Point>` refused for a plain data struct** | **FALSE** | `stdlib_class/instantiate/bounds.rs` (`element_needs_cleanup`) refuses only a struct that holds a resource (E0604); no `compile_pass` sample freezes it either way |
| 3.11 E0709 (field of trait type), E0605 | **confirmed** | `hir_checks/traits/trait_field_gate.rs` (no E0709 sample) ; `compile_fail/oop/trait_no_implementor_value_type.axle` |
| 3.12 capture of a string (E0731), of `self` (E0700) | **confirmed** | `hir_builder/expr/ctrl/lambda_capture.rs` ; `compile_fail/functions/closure_capture_{owned,self}.axle` |
| 3.15 separator `;`/`,`/nothing, no labelled `break`, E0705, or-pattern without binding (E0001), E0745, E0792/E0793 | **confirmed** | `declarations/structs/mod.rs` (`parse_field_separator`) ; `statements/mod.rs` ; matching samples |

### D1-bis — values and handles, decided on 2026-11-24

D1 left writing the contents of a `let` allowed everywhere. On a struct, that was a
write lost in silence: `let p = pts[0]; p.x = 9;` changes a copy. D1-bis separates the
value from the handle, as Swift does, and asks for `copy` where a copy would trap.

**Rule 1 — `let` freezes what the name designates.**

| The `let` names… | `x.f = …`, `x.m()` with `mut self`, `reset(mut x)` | `x = …` |
|---|---|---|
| a value (struct, tuple, `T[N]`) | ✗, hint `var` | ✗ |
| a handle (object, `T[]`, `Shared<T>`) | ✓, the contents stay writable | ✗ |
| a value that contains a handle | the fields ✗ ; what the handle designates ✓ (`f.pixels[i] = …`, `fill(self)`) | ✗ |

A `for … of` variable is a `let`: writing a field of a struct element is refused.
The receiver is never marked: `q.moveBy(1, 1)`, not `mut q.moveBy(…)`.

**Rule 2 — modifying a copy taken elsewhere requires `copy`.**

A `var` initialised from a place (`a[i]`, `h.pos`, a parameter) then partly modified (a
field, a `mut self`, a pass to `mut`) is refused without `copy`. The hint proposes both
writes: `var it = copy a[i];` for a copy, `a[i].f = …` for the element. Replacing the
whole value (`albedo = albedo.times(…)`) needs nothing, as for a number.

**Rule 3 — a `mut` parameter of value type is the caller's value.** `p.x = …` and
`p = Point { … }` both write it (0.20). A parameter is never rebound: `p = …` stays
E0004 on any other parameter.

The words are those of the call mirror: nothing (read), `copy` (duplicate), `mut` (write
the original, parameters and call sites only), `own` (take). There is **no** local
binding `let r = mut a[i]`: it read as a `let` that is written, and it demanded local
borrow rules; `a[i].f = …` or a `mut self` method do the same job.

`let p = h.pos;` stays a read: the decision "no implicit aggregate copy" of
`memory/ownership/aggregates.md` is narrowed to the case where the copy is modified (rule 2).

Effect on smalt: `let mut` → `var` (516 lines); four functions of `gpu/scene.axle` that
copy an element, modify it and write it back move to `self.items[i].f = …` or to `copy`.

Build order: the call mirror, rule 3, rule 1, rule 2.

**Conflict with an existing decision**: D1 (`var`) is not the "mutable `let` by default"
refused in [`surface-refusals-2026-11.md`](surface-refusals-2026-11.md) — `let` stays
immutable, only `let mut` is renamed — but it touches the same surface and must be decided
explicitly.

---

## 0. Verdict in 60 seconds

Axle has a sound backbone: strong typing, exhaustive `match`, `T | null` with `?.`/`??`,
error sets visible in the signature, 4 inferred allocation tiers, `defer`,
monomorphisation, `@derive`. These foundations are to be **kept**.

But the surface syntax accumulates design debts that show within the first hour of
reading the tour:

| # | Topic | Severity | Main remedy |
|---|-------|----------|-------------|
| 1 | `mut` has 3 positions and 2 mutation channels that disagree | **P0** | `let`/`var` for bindings; `mut` means only one thing: "writes through" |
| 2 | `:` has ~11 meanings, including an untyped inheritance list (1st entry = base, the rest = traits) | **P0** | `extends` / `implements`; `:` reserved for type ascription and bounds |
| 3 | `impl Type : Trait { arm => expr }` written *inside* the trait + structural conformance + restricted box path | **P0** | top-level `impl Trait for Type { … }`, orphan rule, `dyn` mandatory for dispatch |
| 4 | Equality: `==` converts, `===` exists, `==` refused on any aggregate (E0761) | **P0** | One strict `==`; `@derive(Eq)` on struct/enum; `===` removed |
| 5 | Ownership/borrow not always visible: a hole in the read-only check of class parameters, silent moves, invisible tiers | **P0/P1** | Close E0283, generalise `copy`, flow diagnostics + `--emit=ownership` |
| 6 | Errors: 3 ways to signal in one collection (`get`→null, `set`→bool, `removeAt`→throw) | **P1** | One convention per kind of operation; exceptions reserved for I/O and parsing |
| 7 | Iteration: 2 protocols, string not iterable, range not iterable from a variable, `dyn Iterator` not iterable | **P1** | One protocol `next() : T \| null`; strings and ranges iterable |
| 8 | `if` is not an expression | **P1** | `if` expression |
| 9 | Two string literal syntaxes (« » and backticks) that lex to the same token | **P1** | One syntax + `"""` for multi-line |
| 10 | Lambdas: capture of a `string` refused, no `self`, no async | **P1** | Capture everything that has a copy protocol (string = ref-bump) |
| 11 | A struct that holds a resource is refused as a collection element (E0604) | **P1** | Collections over any `Eq + Hashable`-able type |
| 12 | Leftovers: local `const` impossible, no nested types, no labelled `break`, fields separated by `;` *or* `,`, … | **P2** | Detail by detail, section 3.15 |

Sections 1 to 3 document and dismantle each point; section 4 assembles the remedies into
one coherent target syntax; sections 5 and 6 give the migration plan and the prioritisation.

---

## 1. Scope and method

### 1.1 Pages read in full

- `language/tour` (full tour, ~1,240 lines: top-level declarations, types, variables, nullables, control flow, operators, tuples, structs, visibility, ownership keywords, lambdas, exceptions, defer, concurrency, modules, FFI, annotations)
- `memory/memory` (memory model, 4 tiers, ownership keywords, drop, defer, guarantees)
- `memory/structs-copy-and-own` (copy semantics, the `copy`/`own` gestures)
- `memory/shared` (Shared<T>, the verbs `share`/`unshare`/`downgrade`/`upgrade`, Weak<T>)
- `language/enums` (backing types, payloads, methods, traits)
- `language/pattern-matching` (all patterns, exhaustiveness)
- `language/generics-and-traits` (bounds, `match type`, `impl` blocks, `@derive`, `when T : Bound`)
- `recipes/oop` (traits, defaults, `dyn Trait`, boxes, `super`)
- `errors/error-handling` (the `!` model, checked everywhere, hierarchy)
- `language/conventions` (naming, layout, ownership idioms)
- `concurrency/tasks-and-async` (spawn/async/Thread, futures)

### 1.2 Evaluation criteria

A syntax point is declared *problematic* if at least one of these criteria holds:

1. **One word, several incompatible meanings** (the reader must know the grammatical context to disambiguate).
2. **Two syntaxes, one meaning** (redundancy), or **one syntax, two meanings** (overloading).
3. **Exception to a rule**: the general case is simple but carries 2 or more exceptions with dedicated error codes.
4. **Invisibility**: an important compiler decision (move, tier, dispatch) has no readable trace on the line of code.
5. **API asymmetry**: two sister operations signal failure differently.

---
## 2. What is good — the keep-list

Before breaking anything, here is what deserves to stay as it is (benchmarked against C++/Rust):

| Axle treatment | Verdict | External reference |
|---|---|---|
| `T \| null` non-null by default + flow narrowing + `?.`/`??`/`??=` | Keep — better than C++ (`std::optional` is verbose, bare pointers) and than Rust (`Option` + `?`; Axle is more readable for null) | Kotlin/Swift |
| `match` expression + compiled exhaustiveness | Keep | Rust |
| Error sets in the return type (`: i32 ! IOException`) with *total* checking | Keep (see 3.5 for the ergonomics) | Unique; better than Java's `throws` (in the type) and Rust's `Result` (zero plumbing) |
| 4 allocation tiers (stack/arena/heap/shared) inferred, no GC, no borrow checker | Keep — the most original trade-off of the language | Neither C++ nor Rust has an inferred arena |
| Prefix verbs `share`/`unshare`/`downgrade`/`upgrade` | Keep — "one word = one gesture", readable like `Rc::clone`/`Arc::downgrade` without parentheses | Rust |
| `defer` per block + `try (r : T = init)` | Keep | Go/Swift |
| `@derive(Eq, Ord, Hashable, ToString, Clone)` | Keep (extend, see 3.4/3.10) | Rust |
| Monomorphisation + turbofish `make<i32>()` | Keep | Rust/C++ |
| Strict signed/unsigned, `-x` refused on unsigned, saturating casts, literals without suffix | Keep — fixes decades of C bugs | C lesson, Rust parity |
| `const` folded at compile time, forward references | Keep | C++ `constexpr` |
| Ranges `0..n` / `0..=n`, range patterns | Keep | Rust |
| Named arguments *checked* at the call site + `_` discard parameter | Keep (see 3.15 for the non-reordering) | C#/Kotlin |
| `pub` / `pub(crate)` / `pub(file)` / `pub(derived)` ladder | Keep (one remark in 3.15) | Rust |
| Catalogue of stable `E…` diagnostics + `--emit=hir` | Keep — a real tooling advantage | Unique |
| Ban on the glob import (`use …::*`) | Keep — explicit > concise | Go |
| `synchronized (lock) { }` on a user lock | Keep | Java |

---

## 3. The anomalies, one by one

### 3.1 `mut` — three positions, two mutation channels, an inconsistency in the middle

#### Finding

`mut` appears in three places, with two different meanings, and the tour claims it
explicitly:

> "One marker, one meaning: `mut` after `let` says the *binding* is written.
> The ownership keywords described below (`own` / `mut` on parameters) are a
> different channel — `mut` in a parameter list says the callee may write
> through the argument — and a declaration may carry both."

Position 1 — binding (`let mut x`): allows **reassignment** *and* writing the fields
through the binding (otherwise E0004, including `x.f = …`, `x[0] = …`, `*x = …`).

Position 2 — parameter (`fn f(mut p : T)`): the callee can write *through* the
argument; for a struct, this is a true in-out (it writes the caller's value).

Position 3 — receiver (`pub fn bump(mut self)`): the method mutates the receiver;
callable even on a `let` binding.

Position 4 — tuple (`let mut (a, b)`): a single `mut` covers all the names.

The tour even gives the example that shows the crack:

```axle
let b = new Box(1);
b.bump();        // ✓ `bump` is declared `mut self`
b.x = 99;        // ✗ E0004 — an ad-hoc write needs `let mut`
```

In other words, on an **immutable** binding:
- calling a method that **mutates the object**: allowed;
- writing `b.x = 99`, which mutates exactly the same object through the same slot: refused.

The permission to write therefore depends on the *syntactic form* of the write (method
call vs field assignment), not on the object or the binding. This is the most
inconsistent point of the surface.

**Status (2026-11-29):** the remedy of option B below is delivered by D1 and D1-bis
(commit `472710305`): `let` refuses reassignment with E0004, `var` allows it
(`crates/1-frontend/axle_parser/src/statements/variables.rs`), `let mut` is refused
(`ERR_LET_MUT_IS_VAR`, `crates/1-frontend/axle_parser/src/messages.rs:373-375`), and
writes through a `mut self` receiver are allowed through either kind of local
(`crates/0-base/axle_common/src/lang.rs:54-71`). The open part is D2 (E0792/E0793 still
emitted, see the Limits table).

#### Why it hurts

- **Two channels that do not compose.** "`let mut` = the binding is written" and
  "`mut` in a signature = write through" are two orthogonal permission axes carried by
  the same word. The reader must memorise a 3×3 table (binding mut or not × param mut
  or not × struct or class) to know whether a line changes state.
- **Code reading is distorted.** A `let b = new Counter();` is presented as immutable,
  yet it mutates through `bump()`. The displayed immutability is a teaching lie.
- **Mental overload of the same token.** `mut` already does the work of two distinct
  words (reassignment vs write-through); every reader must guess which one is meant at
  each occurrence.

#### C++/Rust benchmark

| | For | Against |
|---|---|---|
| **C++** (`const`, `mutable`) | `const` on the *variable* and on the *method* are two axes named differently; `const T&` as a parameter is really enforced | Viral `const`-poisoning, `mutable` and `const_cast` break the model, extreme verbosity |
| **Rust** (`let mut`, `&mut`) | **One coherent channel**: to write is to have `mut` somewhere — binding (`let mut`) *and* signature (`&mut self` / `&mut p`) must express it together; `x.bump()` on a `let` is refused | Verbosity (`mut` everywhere), real friction in use |
| **Kotlin/Swift** (`val`/`let`) | Binding = reassignment only; the mutability of the object is a matter of type. Zero friction | No guarantee "this binding does not mutate"; uncontrolled aliasing is the price |

Axle wrote "the signature, not the binding, carries the permission" — the Kotlin model
applied to methods, but with a Rust-style E0004 on the fields: it took **half of each
model**, hence the inconsistency.

#### Remedy

Two coherent exits are possible; option (B) is the recommended one.

**Option A (Rust/Swift, one strong channel).** An immutable binding forbids *every*
write through it, `mut self` method included. Cost: `var` mandatory for the
Counter/Builder pattern; the tour would have to rewrite its examples.

**Option B (recommended, Kotlin corrected by the call boundary).**
Separate the two axes with **two words** and move the discipline to where it really
counts:

- `let x` / `var x`: the **reassignment** axis. `var` = the binding may be reassigned.
  This is the *only* meaning of these words.
- `mut` no longer means more than one thing, everywhere it appears (parameter,
  receiver): "**the callee may write through**". It never again means "reassignable".
- Writing through a binding (field, index, mutating method) is allowed whatever the
  `let`/`var` declaration — because for a struct, writing into its own copy is harmless,
  and for a class, the object is shared anyway.
- **The immutability discipline migrates to the call boundary**: the "borrowed" parameter
  by default becomes really enforced read-only (generalisation of E0283, see 3.4). Inside
  a frame, we are free; at the boundaries, the contract is checked. This is exactly the
  compromise *interior freedom, boundary discipline*: more flexible than Rust, safer than
  Kotlin, and it fits Axle's escape-analysis mechanics (a read-only parameter is the proof
  of non-escape that allows stack/arena promotion).

```axle
// Before
let mut n : i32 = 0;      // mut = reassignment + fields
let b = new Box(1);
b.bump();                 // ✓ via the signature
b.x = 99;                 // ✗ E0004

// After
var n : i32 = 0;          // var = reassignable, one point and that's all
let b = new Box(1);
b.bump();                 // ✓
b.x = 99;                 // ✓ — same object, same permission as bump()
let p = Point { x: 1, y: 2 };
p.x = 5;                  // ✓ — writes into ITS copy, harmless
```

Details to settle with option B:
- `let mut (a, b)` → `var (a, b)`.
- Enum methods `mut self` (accepted but useless today, see 3.15) lose their `mut`.
- A lint `W-unused-var` flags `var` bindings never reassigned (mirror of Rust's `unused_mut` lint).

---
### 3.2 The colon `:` — eleven meanings, including an untyped inheritance list

#### Finding

Inventory of the meanings of `:` in the tour alone:

1. Type ascription: `let x : i32 = v;`
2. Return type: `fn add(a : i32, b : i32) : i32`
3. Parameter types: `a : i32`
4. **Supertype list**: `class Sprite : Node, Renderable, Serialisable { … }` — "the base class and any traits in one `:` list… it accepts at most one class (a second class is E0033). Every other entry is a trait".
5. **Backing type + traits of an enum**: `enum Level : i8, Area { … }` — the same list here contains an *integer type* followed by traits.
6. Generic bounds: `<T : A + B>`
7. Super-trait: `trait Reader : Closeable`
8. Impl target: `impl i32 : Doubler { … }`
9. Visibility rung: `pub(crate)`, `pub(derived)`
10. Tuple labels: `(w: i32, h: i32)`
11. Named annotation arguments: `@vectorize(width: 4)`

The problem is not the count (C++ and Rust also overload), but meanings 4 and 5: **the list
after `:` is not typed**. The same punctuation, in the same grammatical position (right
after the declared name), accepts:

```axle
class Sprite : Node, Renderable, Serialisable { … }   // Node = base, the rest = traits
enum Level : i8, Area { … }                           // i8 = backing type, Area = trait
```

The reader must know *what each name is* (class? trait? integer type?) to interpret the
list, and the order carries meaning: "Only the first entry may be a base class" (E0033 if
there is a second class). The tour should draw ASCII diagrams to explain the rule:

```
class Sprite : Node, Renderable, Serialisable { … }
─────  ──────────────────────────
base   traits (any number)
class  (at most one)
```

#### Why it hurts

- **Invisible cognitive load.** A declaration `class A : B, C` cannot be read without
  knowing the nature of B and C. With grep, it is impossible to tell class inheritance
  from trait implementation.
- **Meaning 5 is the worst.** `enum Level : i8, Area` puts a *representation type* in the
  supertype list. Two orthogonal notions (memory representation vs behavioural contract)
  in one list.
- **Meaning 8 doubles meaning 6**: `impl i32 : Doubler` reuses the punctuation of generic
  bounds to express an implementation relation.
- **Silent typo in semantics.** Writing `class A : Trait, Base` (traits before the base)
  is an E0033 *at the second class* — the diagnostic is correct but the cause is the
  syntax itself.

#### C++/Rust benchmark

| | For | Against |
|---|---|---|
| **C++** (`class D : public B`, `:` also for access labels and initialisers) | Concise, historical | The C++ `:`-list has exactly the same defect (order carries meaning, `public/protected/private` to repeat); nobody cites it as an example of readability |
| **Rust** (`struct/enum`, `impl Trait for Type`, bounds `<T: B>`) | `:` = **one single** language meaning (ascription/bound); inheritance does not exist, and implementation has its own verbal syntax `impl X for Y` | No class inheritance at all (does not answer Axle's OO need) |
| **Kotlin** (`class C : Base(), Trait`) | Same conciseness as Axle | **The same defect**: untyped list, order carries meaning; Kotlin accepts it with parentheses on the base (`Base()`) — one more piece of noise |
| **Java** (`extends` / `implements`) | Two words, zero ambiguity, grep-able, the nature of each entry is readable | Verbose |

C++ and Kotlin prove that the `:`-list works but remains a permanent point of friction;
Rust proves that a dedicated word (`impl … for …`) makes the relation readable without
grammatical ambiguity.

#### Remedy

Reserve `:` for **one single meaning**: "of type / bounded by" (ascription, return,
parameters, generic bounds, tuple labels). Move the supertype relation to words:

```axle
// Before
class Sprite : Node, Renderable, Serialisable { … }
trait Reader : Closeable { … }
enum Level : i8, Area { … }
impl i32 : Doubler { double => self * 2, … }

// After
class Sprite extends Node implements Renderable, Serialisable { … }
trait Reader extends Closeable { … }
@repr(i8) enum Level implements Area { … }
impl Doubler for i32 { … }        // see 3.3
```

**Status (2026-11-29):** `extends` is parsed (`crates/1-frontend/axle_parser/src/declarations/structs/mod.rs:33`),
and `:` now means "implements" on every declaration (ledger §866, `.claude/roadmap/features.md:166`;
`docs/src/recipes/oop.md:241`), so a class named in that list is E0033. The `implements`
keyword and `@repr(i8)` are not built (no hit); the example above is therefore the
review's proposal, not the decided spelling. Open part: see the Limits table.

- `extends`: exactly one entry possible, the base — classes *and* traits (super-traits).
  The impossibility of having two becomes syntactic, instead of an E0033 to explain.
- `implements`: the traits, without limit, with no constrained order.
- `@repr(i8)` for an enum's backing type: the representation is not a supertype; it joins
  the existing family of annotations (`@derive`, `@link`, `@vectorize`, `@float`). If the
  team wants concision, keep `enum Level : i8` **only** when there are no traits — but the
  annotation removes the mixed case that forces the rule "first entry ≠ trait".
- `<T : Marker>` stays as it is: inside the generics brackets, `:` has a single meaning and
  Rust normalised it.

Cost: two more keywords; benefit: declarations become self-describing and grep-able, and
E0033 disappears.

---
### 3.3 `impl Type : Trait` inside the trait — a three-path mechanism and a table of arms

#### Finding

The design of Axle's traits has **three paths** to satisfy a bound:

1. `class C : Trait` — nominal clause.
2. `impl Type : Trait { arm => body }` — a block written **inside the body of the trait**,
   on the trait author's side, which equips a primitive, a `string`, a struct or an enum.
3. **Structural conformance** — "the class already has every method the trait declares,
   even without naming the trait. The compiler checks the signatures and accepts the
   match" (with the exception E0606 for trait defaults).

The `impl` block has its own micro-syntax, a table of arms that looks like a `match` but
is not one:

```axle
trait Doubler {
    fn double(self) : i32;
    fn triple(self) : i32;
    impl i32 : Doubler {          // inside the trait, trait repeated
        double => self * 2,
        triple => self * 3,
    }
}
```

And the dispatch mechanism adds two heavy restrictions:

- The **box path**: a type equipped by `impl` can float in a trait slot only if its copy
  owns nothing — "take(s) with s : string is E0001, because a box holding a string would
  own a buffer that the box's copy does not release". A `string`, however, is *refcounted*
  and still cannot enter a trait slot.
- "A class is **not** a target" (E0784), "a generic trait is refused for now" (E0780), two
  impls for the same pair (E0783).

Add to these the refusals of polymorphism that make the model full of holes (dealt with
in 3.11): a field typed by a trait refused (E0709), a trait with no implementer refused as
a slot type (E0605).

#### Why it hurts

- **The trait body becomes a dumping ground.** All implementations for all primitives live
  in the trait declaration. A stdlib trait equipping 8 numeric types is unreadable; one has
  to read it with a scroll wheel.
- **An extra micro-language.** `double => self * 2` is a third use of `=>` with different
  semantics (static table, no pattern matching, no guards). Each extra syntax is a page of
  documentation.
- **The trait name is repeated** in its own body (`impl i32 : Doubler` *inside*
  `trait Doubler`) — the tour accepts it ("the trait name is repeated on purpose"), but it
  is noise.
- **Three paths = zero predictability.** To know whether `T : Marker` passes, one must check
  the clause, the trait's impls, *and* structural conformance — with one exception (E0606).
  This is the worst property a type system can have: having to ask the compiler instead of
  reading.
- **Structural conformance breaks refactoring safety.** Adding a method to a class can
  make it enter a bound *accidentally* (and so change the dispatch of a monomorphised
  generic) without touching any declaration.
- **The class/primitive asymmetry.** Path 2 is refused for classes (E0784) — so retroactive
  equipping works only for types with no possible clause; it is a patch for a hole in the
  nominal design, not a mechanism.

#### C++/Rust benchmark

| | For | Against |
|---|---|---|
| **C++** (concepts + templates, duck typing) | Axle's structural conformance is exactly the duck typing of concepts — zero declarations | Gigantic compilation errors, "concept satisfied by accident", unreadable messages; this is the classic complaint about concepts |
| **Rust** (`impl Trait for Type` + coherence/orphan) | One path, a normal method syntax, an orphan rule that makes conflicts impossible, impls grep-able at top level | The orphan rule forbids `impl ForeignTrait for ForeignType` (workaround by newtype); impls are scattered across files |
| **Kotlin/Java** (nominal interfaces + extension functions) | Extension functions to equip primitives without an impl | No generic static dispatch equivalent |

Path 2 of Axle is in fact **a subset of Rust's orphan rule**: "the crate that declares the
trait may implement it for its foreign types". Axle reinvented this special case, but with
a worse syntax and in the wrong place.

#### Remedy

1–2. Delivered (top-level `impl`, orphan rule); see the status below.
3. **Remove structural conformance** (path 3): nominal only. There is exactly one answer to
   "does `T` satisfy `B`?" — read the declarations. For boilerplate, `@derive` and blanket
   impls (`impl<T> Printable for Wrapper<T> when T : Printable`) cover the need.
4. **`dyn Trait` mandatory for every dynamic-dispatch slot** (parameter, field, return,
   variable). Today `r : Reader` and `r : dyn Reader` are identical ("dyn Trait is another
   spelling for a trait-typed receiver"); making the cost visible at each site answers your
   visibility requirement directly. A bare `Reader` in a slot becomes an error with an
   automatic fix.
5. **Repair the box path**: a box is a `Shared` slot — so any *refcountable* value may enter
   it. A `string` is already refcounted: its box costs an `inc`, zero buffer copy. Allowing
   string and `Shared<T>` in trait slots removes the most surprising E0001 of the language.
6. **Lift E0709 and E0605** (see 3.11): a `dyn Trait` field becomes a boxed `Shared` slot,
   consistent with `dyn Trait[]`, which is already supported.

**Status (2026-11-29):** items 1 and 2 are built. An `impl` written inside a trait body is
refused by name (`ERR_IMPL_INSIDE_TRAIT`, `crates/1-frontend/axle_parser/src/declarations/structs/trait_decl.rs:69-79`);
the top-level form `impl Trait for Type` is parsed in `declarations/structs/trait_impl.rs`
and gathered by trait in `crates/2-sema/axle_sema/src/hir_builder/passes/impl_index.rs`;
the orphan check is in `hir_builder/passes/lower_decls.rs:175` (decisions record D4).
Items 3 and 5 are open: structural conformance is still grafted
(`hir_builder/stdlib_class/instantiate/bounds.rs:126-161`). Item 4 conflicts with ledger
§498 (`dyn Trait` decided as a marker that changes no dispatch, `.claude/roadmap/features.md:1425-1443`):
the review's "mandatory `dyn`" is not the decided spelling and is not recorded anywhere
else. Item 6 is open (E0709 still emitted, §83).

This change removes E0780, E0783, E0784, E0606, half of the rows of the *Limits /
Uncabled* table of the Generics page, and the micro-language `arm => body`. E0780 is
still emitted (`crates/2-sema/axle_sema/src/error/msg/trait_binding.rs:40`), as are E0783 and
E0784 (`trait_binding.rs:60,67`).

---
### 3.4 Ownership and borrow — what the code does not show

#### Finding

Axle's memory model is deliberately invisible: no borrow checker, no lifetime, 4 inferred
tiers. It is a defensible choice — but there are four precise visibility leaks.

**Leak 1 — the "borrowed" parameter of classes is not read-only.**
The documentation is ambiguous, and the ambiguity is the symptom:

> "The read-only contract of a plain parameter is enforced (E0283) for self
> and for a struct parameter, whose write would land in a private copy: declare
> it mut p to write the caller's value. **A class or an array parameter is an
> address and its writes reach the caller.**"

So: for `self` and for structs, writing through a bare parameter is refused; for classes
and arrays, it **reaches the caller** — and nothing indicates whether this is legal. Does a
function `fn hit(e : Enemy) { e.hp = e.hp - 1; }` mutate the caller? The contract says
"read-only by contract", the implementation lets it write. This is the exact hole in which
escape analysis can take a wrong decision, and the reader sees nothing in the signature.

**Leak 2 — moves of classes and enums are silent.**
For structs holding references, Axle imposes a gesture at the call line (excellent):

> "A struct that holds an array, an object or a `Shared<T>` is never copied in
> silence. `let b = a;` on one does not compile (E0794)… `keep(copy a)` or
> `keep(own a)`"

But for a class, the move into an `own` parameter, a field or an enum payload happens
**without any gesture**:

> "Storing an owned buffer into an object moves it. `h.w = mine` and
> `new Holder(mine)` give mine's buffer to the object, whose teardown frees it,
> so reading mine afterwards is a compile-time error (E0501)"

The move is discovered *after the fact*, by the error E0501 on the next use line — not on
the line that performed the move. This is exactly your remark: "the borrow/ownership may
not always be visible".

**Leak 3 — the allocation tier is invisible** (stack / arena / heap). The compiler routes
the same `new T(...)` to three different regions with different costs and release moments
("the tier of an object is not written in the source"). The only recourse today:
`--emit=hir`.

**Leak 4 — `Shared<T>` is deeply mutable and has no read-only version.**
`cache.hits = 1` through the handle, `record(mut self)` callable through the handle, and two
tasks writing the same field is a race that "the compiler detects neither". There is no
read-only `Shared` (neither the equivalent of C++'s `Arc<const T>` nor the distinction
`&Arc<T>` / `Arc<T>` of Rust).

#### Why it hurts

- An *inferred* ownership model holds only if the compiler enforces the default contract.
  Leak 1 breaks that contract: the read-only nature of a bare parameter is a convention,
  not a constraint.
- Invisible moves turn E0501/E0506/E0513 into *second-rank* errors: the developer discovers
  the model through diagnostics, not through the code.
- The invisibility of tiers is an ergonomic gain (zero annotation) but a performance
  debugging cost: when the arena retains the memory of an object with a destructor until
  the end of the function ("the rewind happens when the function returns, not when your
  last use of the object is"), nothing in the source explains it.

#### C++/Rust benchmark

| | For | Against |
|---|---|---|
| **C++** | `const T&` is an *enforced* contract; moves are explicit (`std::move`) and visible in the code | A C++ move leaves the source in an indeterminate state; nothing compiled prevents it from being read again |
| **Rust** | Moves are *silent too* (`f(a)` consumes `a`) — but the borrow checker refuses any reuse, so the invisibility costs nothing in safety; `&T` is enforced read-only | The checker imposes its price in friction and lifetimes |
| **Axle, target** | No checker, gestures only where the meaning is ambiguous | The default contract must then be *enforced*, and errors must point at the line that *triggers* the problem |

The lesson of both benchmarks: invisibility is acceptable if (a) the default is enforced,
and (b) the tool shows the decision. Rust holds (b) with its move diagnostics; Axle has the
codes but not the flow tooling.

#### Remedy

1. Delivered (E0283 generalised to bare class and array parameters); see the status below.
2. **Leak 2 — keep the moves silent, make the *diagnostic* immediate:** the syntactic
   alternative (require `move x`/`copy x` for any class passed to an `own` parameter) weighs
   down every call site for information that Rust itself does not show in the syntax.
   Instead:
   - the E0501 diagnostic points at **both** lines (that of the move and that of the use),
     like Rust's E0382;
   - `axle build --emit=ownership` (or an IDE view) annotates each transfer line and the
     tier of each allocation — the same mechanism as the already-documented `--emit=hir`;
   - an optional lint `strict-ownership` (enabled per file via `axle.toml`) requires the
     explicit gesture at each transfer from a named binding — for codebases that want total
     visibility.
3. **Leak 3 —** keep the inferred tiers, but publish `--emit=ownership` (above) and document
   in the messages of the E05xx codes *which tier* is concerned.
4. **Leak 4 —** introduce read-only into the handle: `Shared<readonly Cache>` (built by
   `share readonly x` or by automatic upcast from `Shared<Cache>`): fields and `mut self`
   methods forbidden through it. This is C++'s `Arc<const T>` at zero cost, and it gives the
   vocabulary to document invariants under concurrency.
5. **Unify the copy verb.** Today: `copy` for structs, `[...xs]` for arrays, `clone()` for
   classes, implicit ref-bump for `Shared`, `share x` to promote. Propose `copy x` as the
   universal gesture (struct → deep copy, class → `clone()`, array → duplication, `Shared` →
   ref-bump, `string` → ref-bump) and deprecate `[...xs]` as a kept sugar. One word to learn,
   one copy protocol to declare per type.

**Status (2026-11-29):** remedy 1 is delivered. Bare class and array parameters are
enforced read-only: `crates/2-sema/axle_sema/src/hir_checks/ownership/receiver_mut.rs` and the
samples `tests/samples/compile_fail/ownership/readonly_class_param_field_write.axle` and
`readonly_array_param_element_write.axle` (names as the review cites them, under the
`tests/samples/compile_fail/ownership/` folder). The review's own table (§0 row 5 and the verification table of D1) marks
the leak as FALSE for that reason. Open, staged in the ledger:
- remedy 2 (`--emit=ownership`, the `strict-ownership` lint, the two-line E0501): **§910**;
- remedy 3 (tier documentation in the E05xx messages): under §910;
- remedy 4 (`Shared<readonly T>`, leak 4): **§909**;
- remedy 5 (one copy verb): **§911**.
Leak 2 (silent class move) is not reproduced in this lot.

---

### 3.5 Errors: a good `(R ! E)` model betrayed by three stdlib conventions

#### Finding

The model is solid: the error set lives in the return type
(`fn divide(a : i32, b : i32) : i32 ! ArithmeticException`), checked *without any
exception* (no unchecked family), three ways to discharge (inline handler `expr catch e { … }`,
silent propagation, `try/catch`), `finally`, `try (r : T = init)` for resources, `defer` as a net.

But the tour page itself documents an API asymmetry in the collections:

| Operation | Out of bounds | Why (according to the doc) |
|---|---|---|
| `get(i)` — read | returns `null` (`T \| null`), unwrapped with `??` | "The read has an obvious “no value” answer" |
| `set(i, v)` — write | returns `false` and writes nothing | "A boolean answer, not an exception" |
| `removeAt(i)` — removal | **throws `IndexOutOfBoundsException` (checked)** | "There is no value to return, so it signals failure as an exception" |

Three signalling modes in one class, for operations of the same nature (indexed access). And
the tour specifies that forgetting the catch is E0005 — so the cost of the third mode is
mandatory boilerplate everywhere:

```axle
try {
    xs.removeAt(5);
} catch e : IndexOutOfBoundsException {
    println("index out of range");
}
```

Other frictions of the model:
- `catch` has two grammatical forms (expression operator and `try` clause) — acceptable but
  to be documented side by side.
- The inline handler must "end on a value statement of the guarded type" — a fine rule that
  deserves sugar.
- `!` in type position collides visually with three other meanings of `!`: logical negation
  (`!ok`), `!=`, `!is`. Four meanings, disambiguated by grammatical context.
- `throw` without `new` (`throw NotFound(path)`) is an exception to the general rule of
  construction.

#### Why it hurts

- The asymmetry `get`/`set`/`removeAt` forces the reader to know *each* API to know how to
  handle the failure. This is exactly the burden the `(R ! E)` model was supposed to remove.
- Checked exceptions for index violations (a programmer bug, not a predictable state) fill the
  code with `try/catch` that catches nothing — the Java anti-pattern the model claimed to correct.

#### C++/Rust benchmark

| | For | Against |
|---|---|---|
| **C++** | Unchecked exceptions: zero boilerplate; `at()` throws, `[]` is UB — the choice of mode belongs to the caller | Nothing is visible in the signatures; the model Axle corrects |
| **Rust** | A single mode: `Option`/`Result` + `?`; `get(i) -> Option<&T>`, `remove(i) -> Option<T>`; no exception at all | `Result` is verbose for I/O rich in errors; `?` compensates |
| **Axle, target** | `(R ! E)` keeps the visibility without the `Result` plumbing | The stdlib must **unify** the mode per kind of operation |

#### Remedy

1. **One convention per kind** (applied to the whole stdlib):
   - read/lookup → nullable: `get(i) : T | null`, `removeAt(i) : T | null` (returns the removed value or `null`);
   - boolean write → `bool`;
   - **exceptions reserved for environmental failures** (I/O, parsing, network) and internal invariants — never again for indexing.
   `removeAt` stops throwing; the tour's example becomes `let v = xs.removeAt(5) ?? return 1;` or an explicit test.

   **Status (2026-11-29):** `get` returns `T | null` and `set` returns `bool`
   (`crates/5-stdlib/axle_stdlib/axle/collections/arraylist.axle:222,270`). `removeAt` still
   declares `T ! IndexOutOfBoundsException` (`arraylist.axle:322`): open, ledger I-17.
2. **Lighten the catch**: allow `catch { … }` without a binding (the error set is inferred from
   the clause), and `catch e { … }` without a type (likewise). Keep `catch e : T` for filtering.
   Open, ledger I-18.
3. **Explicit `rethrow`** in a handler (re-raise `e` without re-typing it). Not built as a
   keyword (no `rethrow` in the lexer); re-raising a catch binding with `throw e` is already typed as
   the class the clause names (tests `test_rethrow_a_rethrown_binding_is_covered_as_the_class_it_is_typed`,
   `crates/2-sema/axle_sema/src/hir_analyses/effects/call_effects.rs:767-784`). Decisions record D13.
4. Keep `!` (the migration cost of one word for another is greater than the gain), but add an
   official formatting rule: spaces around `!` in type position (`: i32 ! IOException`) to
   distinguish it from negation.
5. Document `throw T(...)` as *the only* construction form in throw position, next to
   `new T(...)` — or abandon it for `throw new T(...)` if regularity takes precedence.

---

### 3.6 Equality: `==` that converts, `===` that lingers, aggregates without equality

#### Finding

Three layers of rules:

1. `==` "converts operands (widening, nullable payloads)" — the comparison silently converts
   (inherited from C/JS).
2. `===` "is equality with nothing converted: both sides must be the **same type**" (E0772
   otherwise) — a second operator exists because the first is lax; on strings it also compares
   the content, on objects the address.
3. `==` is **refused** on any aggregate: "A `struct`, a tuple, a fixed-size array, a SIMD
   vector, or a `T | null` over one of them cannot be compared with `==`" (E0761). Documented
   cascading consequence: a plain data struct cannot even be stored in an `ArrayList` ("a
   collection compares its elements, and a struct has no equality").

#### Why it hurts

- Two equality operators is the JS disease; Axle adds a C layer (implicit conversion) that
  *creates* the need for the second.
- E0761 on aggregates is the deepest hole of the language in practice: `p == q` on a `Point`
  struct is refused, `ArrayList<Point>` is refused, a `HashMap<Point, V>` is unthinkable — yet
  Axle's `@derive` already knows how to generate `equals`… only for classes.
- The rule "string compares by content under `==` **and** under `===`" makes the operator pair
  inconsistent with itself (why two operators that do the same thing on strings?).

#### C++/Rust benchmark

| | For | Against |
|---|---|---|
| **C++** | `==` resolved by overloading; implicit conversion possible (historic danger) | No default for structs (before C++20 `= default`) |
| **Rust** | A single `==` (`PartialEq`), **no** implicit conversion, `#[derive(PartialEq, Eq)]` everywhere — structs, enums, tuples, arrays included | Requires the notion of derivable traits on every type (Axle has it, but restricted to classes) |
| **JS/TS** | Converting `==` + strict `===`: the nightmare everyone cites | — |

Rust shows that **a single strict operator + universal derivation** covers every need; Axle's
`==`/`===` pair is a permanent cost with no benefit once `==` stops converting.

#### Remedy

1. **Remove `===`** (and the E0772 page with it).
2. **Make `==` strict**: no operand conversion (the strict signed/unsigned regime already does it
   for integers; generalise to numeric widening and nullable payloads).
3. ~~**Allow `@derive(Eq, Ord, Hashable)` on `struct` and `enum`** (today E0012) and make `==` the
   sugar of `equals` when derived. Tuples and `T[N]` of `Eq` types gain structural equality for free.~~
   — **partly delivered**: `@derive(Eq, Hashable)` is accepted on `struct` and `enum`
   (`crates/1-frontend/axle_parser/src/declarations/derive/value.rs`; ledger §582). `Ord` is still
   refused on a value type (`ERR_DERIVE_VALUE_TRAIT`, `crates/1-frontend/axle_parser/src/messages.rs:259-260`).
   Tuples and `T[N]` equality: open (§582 still 🟡).
4. Classes remain identity-equal by default (`@derive(Eq)` for value), and `equals()` stays
   callable — the identity/value distinction becomes a property of the type, not of the operator.

```axle
// Before
struct Point { x : i32; y : i32; }
// p == q  → E0761 ; no ArrayList<Point> ; no derive

// After
@derive(Eq, Ord, Hashable) struct Point { x : i32; y : i32; }
if (p == q) { … }                       // structural
let seen : HashSet<Point> = …;          // possible
// === removed ; == no longer converts anything
```

**Status (2026-11-29):** remedy 1 is **not** built: `===` / `!==` (identity, E0772 on a value)
is the language decision of ledger §582 (`.claude/roadmap/features.md:3295-3323`), so the
review's removal is rejected there; the decisions register has no row for it (staged §908).
`Ord` on the proposed `Point` example is refused as above.

---
### 3.7 Iteration: two protocols, four E0517 refusals, and an internal contradiction

#### Finding

- Two iteration protocols coexist: `Iterator<T>` (`hasNext`/`next`) and `Iterable<T>`
  (`nextSlot`/`elementAt`, "the form for elements that live in storage with holes").
- Documented refusals: a string is not iterable (E0517 — "index over a range instead"),
  `T | null` is not iterable, **a range held in a variable/field/call is not iterable**
  ("for … of over a range held in a variable, field or call | Refused (E0517)"), a tuple binding
  in the loop head is refused (E0754).
- And an **internal contradiction**: the operator table asserts "Range | `0..n` `0..=n` |
  **First-class values**", while the Limits table refuses to iterate a range that is not written
  literally in the head of the `for`. A first-class value that cannot go through a variable is
  not first-class.
- A trait-typed iterator is not iterable: "A trait-typed value (`it : Iterator<i32>`) is not
  iterable by `for … of`. Take the concrete class." — which forbids returning a polymorphic
  iterator from a function.
- `HashMap` iterates only over its keys; there is no `(K, V)` pair iteration.

**Status (2026-11-29):** the range contradiction is resolved: "A range is a value and a type.
`Range<i32>` is writable on a parameter, a field, a local" (`CHANGELOG.md:46`, release 0.24.0).
The bullet about a range held in a variable is kept as the 0.23 finding.

#### C++/Rust benchmark

| | For | Against |
|---|---|---|
| **C++** (`begin()/end()`) | A single protocol, arbitrary iterator types | The protocol is low level (no safety), but *one* |
| **Rust** (`Iterator::next() -> Option<Item>`) | **One protocol**; the end is `None` — a single `fn next` replaces `hasNext`+`next`; `for` accepts everything `IntoIterator`, including ranges, `&str` (chars), boxed iterators (`Box<dyn Iterator>`) | — |
| **Axle** | The dual protocol answers a real case (sparse slots) but at the price of two contracts to implement | Each E0517 refusal is a wall in the normal flow of the code |

Rust's `next() -> Option` solves *at the same time* the dual protocol (end = `null`) and the
problem of sparse slots (`nextSlot` is only an internal optimisation, not a surface contract).

#### Remedy

1. **A single protocol**: `trait Iterator<T> { fn next(self) : T | null; }`. The end = `null`;
   `hasNext` disappears; `Iterable`/`nextSlot` becomes an implementation detail of the stdlib,
   not a second public contract.
   **Status:** not built. `hasNext` and `nextSlot` are still present in
   `crates/5-stdlib/axle_stdlib/axle/collections/collections.axle` and `arraylist.axle`.
2. **String iterable**: `for (c of s)` yields a `char` (UTF-32). Indexing stays available; the
   E0517 on strings disappears.
   **Status:** not built. E0517 is still emitted
   (`crates/2-sema/axle_sema/src/error/msg/flow.rs:370`).
3. Delivered (ranges are values; `CHANGELOG.md:46`).
4. **`dyn Iterator<T>` iterable** via the box path (consistent with 3.3.5) — returning a
   polymorphic iterator from a function becomes possible again.
   **Status:** not built; the refusal is sampled
   (`tests/samples/compile_fail/loops/for_of_trait_typed_iterator.axle`).
5. **Pairs over maps**: `for ((k, v) of map)` — raises E0754 for the legitimate case of an
   iterator of tuples. Not verified in this lot.

---

### 3.8 `if` is not an expression, and blocks yield nothing

#### Finding

- "`cond ? a : b` … An expression; an `if` is a statement", and the tour accepts it: "an `if` is a
  statement, so there is no `let x = if …` form to reach for instead".
- `match` arms in expression position are bare expressions; in statement position they may be
  blocks `{ … }`.
- Result: to choose a value, three disjoint tools — the ternary (2 branches), `match` (n
  branches), and no `if/else` expression form.

#### Why it hurts

- The ternary is unreadable from the second nested condition; `match` becomes mandatory for a
  simple value-producing `if/else`; the `match` ceremony with a `_` arm for two cases is noise.

#### C++/Rust benchmark

| | For | Against |
|---|---|---|
| **C++** | Ternary + `if` statement; C++ has no `if`-expression either (initialiser arrays serve as a workaround) | Nobody cites C++ as an ergonomics reference here |
| **Rust** | `if` is an expression, blocks yield their last expression — the ternary does not exist and nobody misses it | Value blocks require the discipline "no `;` on the last expression" (classic source of `;` errors) |
| **Kotlin/Swift/Scala** | `if` expression everywhere | — |

#### Remedy

1. **`if` becomes an expression**: `let level = if (lum > 0.5) 7 else 3;`.
   **Status:** not built; the ternary is still parsed (`crates/1-frontend/axle_parser/src/expressions/infix.rs:45`).
   Decided on 2026-11-27 (ledger §869, `.claude/roadmap/features.md:208`), not built.
2. `?:` kept as sugar** during the migration, removed in the next edition (or kept — the least
   of evils; but it must no longer be the only choice for two branches).

---
### 3.9 Strings: two literal syntaxes that lex to the same token

#### Finding

> "A `string` literal has two interchangeable spellings — the classic double-quote and the
> TS-style backtick — that lex to the same token and both support `${…}` interpolation" — the
> backticks also span newlines.

```axle
println("hi ${name}");
println(`hi ${name}`);     // identical; backticks also span newlines
```

#### Why it hurts

- Two spellings for one meaning = unintended style divergence between files, noisy review
  diffs, lint rules to write.
- The backticks are *almost* interchangeable — except for multi-line — so the real rule is "two
  meanings for two spellings, but one of the meanings is allowed by both": the worst of both worlds.
- Confusion with TS template literals *and* with a possible future use of backticks (Rust-style
  raw strings `r#"…"#` or Go).

#### C++/Rust benchmark

| | For | Against |
|---|---|---|
| **C++** | `"…"` and `R"(…)"` raw: two distinct meanings (escaped vs raw) | The `R"(…)"` spelling is ugly but unambiguous |
| **Rust** | `"…"` + interpolation via macros; `r"…"` for raw | — |
| **TS/JS** | `'` `"` `` ` `` : three spellings, two meanings — ES5 history, cited as a debt | — |

#### Remedy

One ordinary spelling `"…"` with `${…}`. Multi-line: `"""…"""` (Python/Swift/Rust-2021), or keep
the backticks **exclusively** for multi-line (a distinct role, no more synonymy). The first option
is recommended: one more token, zero synonyms.

**Status (2026-11-29):** not built. The backtick still lexes as a string literal
(`crates/1-frontend/axle_lexer/tests/literals.rs:125-139`); there is no `"""` token. Ledger I-13
(`.claude/roadmap/features.md:1497`), decisions register D12.

---

### 3.10 Generic collections × structs: the deepest practical hole

#### Finding

> "A struct that holds an array, an object or a `Shared<T>` is refused as their element
> (E0604). A struct of plain data is refused too, for another reason: a collection compares its
> elements, and a struct has no equality (E0761). Use a plain array of the struct, or hold the
> data in a class and store `Shared<T>` handles."

Tally: `ArrayList<i32>` works. An element with an owned destructor is refused in collections
("Owned class element with a destructor in a stdlib collection… Refused (E0604) | Use `Shared<T>`").

**Status (2026-11-29): the claim "`ArrayList<Point>` is refused" is FALSE** (see the verification
table): `crates/2-sema/axle_sema/src/hir_builder/stdlib_class/instantiate/bounds.rs`
(`element_needs_cleanup`) refuses only a struct that holds a resource (E0604); no `compile_pass`
sample freezes the plain-struct case either way. The E0604 part of the finding stands.

#### Why it hurts

- A struct that holds a resource is refused as a collection element; the official answer is
  "a native array or `Shared<T>`" — that is, losing dynamic size or paying the refcount.
- The root cause is not technical (monomorphisation can do everything) but the absence of
  derivable equality on structs — see 3.6, same root.
- E0604 is the direct consequence of the rule "an `own` parameter requires a gesture from the
  caller for structs": the collection does not know which gesture to write. The C++/Rust solution
  (collections that move) is available as soon as struct moves are handled *by the collection*,
  not by the call site.

#### C++/Rust benchmark

| | For | Against |
|---|---|---|
| **C++** (`std::vector<Point>`) | Any copyable/movable type; the default value everywhere | No checks, implicit deep copies |
| **Rust** (`Vec<Point>`, `HashMap<Point, V>`) | Any type `T`; `Eq`/`Hash` derived for keys; explicit moves from the borrow checker's point of view | — |
| **Axle** | The E0604 constraint protects against a possible double release | The price is the prohibition of the most banal case |

#### Remedy

1. Extend `@derive(Eq, Ord, Hashable)` to structs/enums (already the remedy of 3.6) → the equality
   constraint on collections falls.
   **Status:** `Eq` and `Hashable` are delivered on structs and enums; `Ord` is refused on a
   value type (see 3.6).
2. Define the collection-element contract: the element must be **copyable through the unified copy
   protocol** (3.4 remedy 5) or **movable by the collection** (the collection takes the element with
   the same right as an `own` parameter — the caller writes `list.add(move p)` *only* if `p` is not
   copyable). `ArrayList<Point>` with `Point` deriving `Eq`: allowed, zero gesture. `ArrayList<Buf>`
   (a struct with an array): allowed through explicit `copy`/`move`.
   **Status:** the first half holds for plain structs (see the FALSE claim above). The gesture-based
   contract for structs holding arrays is not verified in this lot.
3. Elements with an owned destructor enter through the same mechanism (the collection owns, its
   teardown releases) — E0604 falls.
   **Status:** E0604 is still emitted; it is an intended refusal in the ledger
   (`.claude/roadmap/object-sharing.md:203`, "the cure is unchanged").

---

### 3.11 Holes in polymorphism: `dyn Trait[]` ok, `dyn` field refused, non-boxable primitive for a string

#### Finding

Four refusals that form an incoherent checkerboard:

| Capability | State |
|---|---|
| Parameter typed by a trait (dynamic dispatch) | OK (boxed for value types) |
| `dyn Trait[]` — heterogeneous array | OK |
| **Field** typed by a trait | Refused E0709 — "Store the concrete class type in the field instead of the trait" |
| Trait slot for a **trait with no implementer** | Refused E0605 |
| **String** in a trait slot | Refused E0001 (box not release-safe) |
| Trait-typed iterator via `for…of` | Refused E0517 |

#### Why it hurts

- A field `r : Reader` is the base brick of OO (injection, strategy); refusing it forbids the most
  banal pattern in the world, while an *array* of the same type passes.
- E0605 makes it illegal to declare an API before its implementers exist (contract first, impls
  after) — Java, C++ and Rust all allow it.
- The non-boxable string is particularly glaring: it is *already* refcounted; its box is an `inc`.

#### C++/Rust benchmark

| | For | Against |
|---|---|---|
| **C++** | Base pointer/reference everywhere: fields, arrays, before any impl (`virtual` afterwards) | Requires inheritance; no trait on a primitive |
| **Rust** | `Box<dyn Trait>` in a field, a param, a return, before any impl; free `impl Trait for str`/`i32` | Fat pointers (memory cost) — Axle chose tag-in-object, a legitimate choice |
| **Axle** | RTTI tag + on-the-fly box: the mechanism already exists (parameters and `dyn Trait[]` prove it) | The refusals E0709/E0605/E0001 (string) are conservative guards, not limits of the mechanism |

#### Remedy

The box becomes a `Shared`-slot (see 3.3.5): any refcountable or movable type inside a `Shared`
may float in a `dyn` slot. Then:
- `dyn Trait` field allowed (stored as a boxed handle) — E0709 falls;
- E0605 falls (the slot no longer requires an implementer *already present*, only at the time of
  boxing);
- string boxable by ref-bump — E0001(string) falls;
- `for (x of it)` accepts `dyn Iterator<T>` — the last E0517 falls.

**Status (2026-11-29):** not built. E0709 is still emitted (`crates/2-sema/axle_sema/src/error/msg/unsupported.rs:111`),
E0605 (`crates/2-sema/axle_sema/src/error/msg/oop.rs:57`); the trait-typed field is the ledger
entry §83 (`.claude/roadmap/features.md:570-630`). The `for…of` refusal is open (3.7).

---
### 3.12 Lambdas: capture of a `string` refused, no `self`, no async

#### Finding

> "A lambda that reads an enclosing binding captures it by value. The capture
> is restricted: a by-value scalar, or a `Shared<T>` handle."

Table of refusals: capturing an "owning / non-scalar value" (E0731), writing a capture (E0733),
a capturing closure in `spawn` or living beyond an `await` (E0734), referencing `self` or nesting
a capturing lambda (E0700), no `async (params) => body` (parse error).

#### Why it hurts

- **Capturing a `string` is refused** although it is refcounted — its capture is an `inc`, exactly
  as the already-allowed `Shared<T>`. It is the most counter-intuitive refusal of the language: a
  closure `let greet = (x : i32) => "hello ${name} " + x` is illegal if `name` is a local string.
- No capture of `self`: OO callbacks (listener, visitor) cannot be written.
- No async lambda: consistent with "async must be a fn", but it pushes to named functions in
  cascade for two lines.

#### C++/Rust benchmark

| | For | Against |
|---|---|---|
| **C++** | `[=]`, `[&]`, `[x = std::move(x)]`: everything is capturable, management is manual | Dangling references by reference capture — the classic C++ bug |
| **Rust** | Capture by usage mode (automatic move/borrow), explicit `move`, `Fn/FnMut/FnOnce` | Closure trait annotations are verbose in signatures |
| **Axle, target** | Restricting to copyable is a *defensible* position (zero dangling possible) | But it under-includes refcounted types (string) that the model already handles |

#### Remedy

1. **Allow the capture of any type with a copy protocol** (3.4 remedy 5): scalars, `string`
   (ref-bump), `Shared<T>` (ref-bump), simple enums, data structs (`copy`). Ownership-only types
   stay capturable through an explicit `move`: `(x) => … move owner` (the closure becomes the
   owner, a single call possible — the `FnOnce` equivalent).
2. **Allow the capture of `self`** in the form `Shared<Self>` (ref-bump) — the class must be
   shareable, otherwise an explicit error.
3. Keep the prohibition on writing captures (value copy, consistent) and the prohibition on async
   lambdas (a named `async fn` is enough; keep the rule).

**Status (2026-11-29):** not built. E0731 and E0700 are still emitted
(`crates/2-sema/axle_sema/src/error/msg/unsupported.rs:23,32`); no `move` keyword. Open:
`.claude/roadmap/features.md` §3.5 (lines 1061-1076) and I-23 (line 1504); decisions register D14.

---

### 3.13 Constructors: a three-part ceremony

#### Finding

- The keyword `constructor`, overloading by arity/type with refusal of ambiguity (E0774), `super(...)`
  mandatory as the first statement (E0777), reference fields not assigned = E0740, field initialisers
  prepended to constructors.
- A struct is written as one literal `Point { x, y }`; a class requires constructor + assignments +
  `self.x = x` repeated.

#### Why it hurts

- The boilerplate `constructor(x : i32, y : i32) { self.x = x; self.y = y; }` is the most typed line
  of the language; the tour shows it in *every* example.
- The trio E0774/E0777/E0740 is coherent but leaves the beginner facing three assembly errors before
  their first object.

#### C++/Rust benchmark

| | For | Against |
|---|---|---|
| **C++** | Member init lists, delegating constructors, CTAD | Heavy syntax (`: x(x)`), no repeatability |
| **Rust** | No constructor: convention `Point::new(x, y)` + struct update syntax `..base` | Identical boilerplate, moved into a function |
| **Kotlin** | **Primary constructor in the header** `class Point(val x: Int, val y: Int)` — zero body | — |
| **Swift** | `init` + automatic memberwise initializer | — |

Kotlin shows that one can keep an explicit constructor *and* remove the assignment boilerplate.

#### Remedy

1. **Primary constructor in the header**, fields declared in the parameters:

```axle
// Before
class Point {
    x : i32;
    y : i32;
    constructor(x : i32, y : i32) {
        self.x = x;
        self.y = y;
    }
}

// After
class Point(pub x : i32, pub y : i32) { … }   // fields auto-declared, auto-assigned
```

2. `constructor` stays for secondary constructors and complex logic.
3. `super(...)` stays explicit when the base requires one (the rule is good); the possibility of
   omitting it when the base has only one compatible constructor.
4. E0740 stays (an excellent non-null-at-construction rule).

**Status (2026-11-29):** item 1 is not built; staged as §907 (`class Point(pub x : i32)` is not
parsed). Items 2 and 4 describe the current state. Item 3 was not verified.

---

### 3.14 API and naming: the small cracks

| Crack | Finding (doc) | Remedy |
|---|---|---|
| Size | `.length` *property* on array/string; `.size()` *method* on collections; `size()` defended in Conventions ("size() not len") | One name: `.length` (property, O(1), everywhere) — array, string, ArrayList, HashSet, HashMap |
| Rounding | `x.round() : i64`, `x.floorToInt()`, `x.ceilToInt()`, `x.truncToInt()` — two families of names for four siblings | `.round() .floor() .ceil() .trunc()` — all `: i64`, saturating |
| Conversions | `x.toString()` (method) vs `text::f64ToString(2.0)` (free function) vs `idx.toString()` | `ToString` implemented (via the impls of 3.3) on every primitive; the free `xToString` deprecated |
| `math::` | Methods on primitives (`x.sqrt()`) + free functions (`math::atan2`) — a "two-line" rule accepted | Accept the rule and document it in the IDE (hover); otherwise everything as extension methods via impls |
| Collections | `get`→null, `set`→false, `removeAt`→throw | See 3.5 |
| `Iterable` vs `Iterator` | Two protocols | See 3.7 |
| `mut self` on enum | Accepted but "there is nothing to write through" — assigning self = E0001 | Remove `mut self` from enums (parse error with a fix) |
| `clone()` / `copy` | Classes: `clone()`; structs: `copy`; arrays: `[...xs]` | Unified copy protocol (3.4 remedy 5) |
| Mixed conventions | `toString`/`equals`/`hashCode`/`compareTo` (Java), `is…` (Kotlin), `Serialisable` (British English) | Adopt a single dictionary and document it in Conventions; keep the Java names, which have massive precedent |
| `void` | Statement position only | Keep (rarely painful) |

**Status (2026-11-29):** the size and naming family is the open ledger entry §512
(`.claude/roadmap/features.md:3251`, row "longueur": `s.length` vs `xs.size()`). `ArrayList`
has `size()` (`crates/5-stdlib/axle_stdlib/axle/collections/arraylist.axle:72`). The rounding family
is still defined (`crates/5-stdlib/axle_stdlib/axle/numeric/math.axle:368-383`: `truncToInt`,
`floorToInt`, `ceilToInt`) and has no ledger entry: staged as §912. The `mut self` on enum row and
the copy row were not re-verified (the copy row is §911).

---
### 3.15 Leftovers: everything else, with a remedy

1. **Field separators `;` *or* `,`** — "Fields are separated by `;` (or `,`, which the parser also
   accepts)". Accepting two separators is a parser debt, not a tolerance: the documentation examples
   mix both (`pub owner : string,` in one class, `value : i32;` in another).
   **Remedy**: one only — `;` (fields are declarations, like `let`; enum variants stay with `,`).
   **Status:** open (`parse_field_separator`, `crates/1-frontend/axle_parser/src/declarations/structs/mod.rs:95`);
   ledger §15.5, PROP-029 (`.claude/roadmap/features.md:1144-1169`).
2. **No local `const`** — "`const` … Not a local-binding keyword". **Remedy**: allow `const` in any
   scope (folded at compile time like file-scope ones), for named temporaries of layout computations.
   **Status:** refused still (`messages.rs:383`); staged as §913.
3. **Nested types forbidden** — "A nested class / struct / enum / trait / type … Refused (E0705)".
   **Remedy**: allow private classes/structs/enums in function and class bodies (case: local tree
   nodes, state machines); keep the ban on `use` in statements.
   **Status:** E0705 still emitted (`crates/2-sema/axle_sema/src/error/msg/unsupported.rs:96,103`); staged as §914.
4. **No labelled `break`/`continue`** — "a break or continue applies to the innermost enclosing loop".
   **Remedy**: `break outer;` (C/Java/Rust); nested loops without a label force boolean flags.
   **Status:** open, ledger I-12 (`.claude/roadmap/features.md:1496`).
5. **Or-patterns: binding entirely forbidden** — "`Some(x) | None` is rejected, because the `None`
   branch would leave `x` uninitialised". **Remedy**: allow it when *all* branches bind the same
   names and types (the Rust rule); keep the refusal for heterogeneous bindings.
   **Status:** open (E0001 `or_pattern_binding`, `crates/2-sema/axle_sema/src/error/msg/flow.rs:284`); staged as §914.
6. **Guards not counted in exhaustiveness** — standard and correct (identical to Rust). Keep, but the
   error should suggest the irrefutable arm.
7. **Class patterns refused on structs** (E0776 — "read its fields directly"). Acceptable (value
   semantics), but the message should cite the literal form of comparison; to be revisited if structs
   gain derived equality (3.6).
8. **No floating-point patterns** ("Float literal in pattern position | Not parsed"). Correct (naive
   float comparison is a trap); keep, but offer an `approx(1.5, tol: 0.01)` pattern in the stdlib.
9. **Named arguments not reorderable** — "`checker(cells: 1, size: 2)` is an error (E0745), not a
   reorder". The label checks but does not reorder: half the usefulness of the C#/Kotlin feature.
   **Remedy**: allow reordering among *named* arguments (positional ones stay first).
   **Status:** E0745 still the refusal; open, ledger I-16 (`.claude/roadmap/features.md:1500`).
10. **Struct-literal / block ambiguity** — `if x { … }` vs `if (P { a: 1 }.ok)`: the documentation describes
    the contextual resolution ("A `{` opens a block only at the head of a construct…"). Fragile.
    **Remedy**: require parentheses when a struct literal opens an `if` (`if (p.ok) { … }` stays simple) —
    keep the current rule but write it in the style guide, not only in the tour.
11. **Integers wrap on overflow** — "signed integers (wrap on overflow)", whereas division by zero
    *aborts* and overflowing `const`s are compile errors. An inconsistency of philosophy: a wrong
    arithmetic result passes silently, a zero index terminates the process. **Remedy**: overflow checks
    in debug builds (Rust parity), wrap in release, `checked.add()`/`saturating.add()` in the stdlib —
    and the table of operations becomes coherent.
    **Status:** partly delivered in 0.24.0: intent methods `wrappingAdd` / `checkedAdd` etc. exist
    (`crates/2-sema/axle_sema/src/error/msg/integer_intent.rs`). Debug-build overflow checks are not built.
12. **`mut` struct parameter is not first class** — "A function with a `mut` struct parameter cannot be used
    as a function value (E0792)"; nor constructor, async fn, extern "C", lambda, spawn target (E0793). The
    cause is the ABI ("a call through a value passes every argument by value"). **Remedy**: a unified ABI —
    a `mut p : Point` *always* passes by address (it is an in-out); E0792/E0793 disappear.
    **Status:** both still emitted (E0792 `error/msg/unsupported.rs:68-76`, E0793 `hir_checks/ownership/mut_struct.rs`);
    ledger I-21 (`features.md:1503`), decisions register D2.
13. **`use std::a::b::name` with no glob and no re-exports** — verbose on large modules. Keep (explicit),
    but add module re-exports (`pub use …`) so that crates expose façades.
14. **No documentation comments** — the documentation uses only `//`; no `///` or documented `/* */`
    blocks anywhere. **Remedy**: document (or add) `///` + `/* */`, and an `axle doc`.
    **Status:** `///` lines are accepted by the parser (`skip_doc_comments`, `crates/1-frontend/axle_parser/src/declarations/structs/trait_decl.rs:72`
    and `declarations/structs/class.rs`); whether they are rendered (`axle doc`) was not verified.
15. **`!` has four meanings** (`!x`, `!=`, `!is`, error set) — the grammatical context suffices, but the
    style guide must impose spaces in type position.
16. **`pub(derived)`** — a rung named by a *set of types* in a ladder of *places*. A clear name, but the
    tour must explain it twice. Keep as it is (P3) or rename `pub(sub)`.
17. **`@derive` refused on a generic** — "Write the members by hand". With monomorphised editions the derive
    could apply to the instantiation; P2, not blocking.
    **Status:** refused for value types (`ERR_DERIVE_ON_GENERIC_VALUE`, `crates/1-frontend/axle_parser/src/messages.rs:257-258`);
    not verified for classes.
18. **`>>>=` and the compound family pushed to the extreme** — the family is complete (each binary has its
    `op=` form), but `>>>=` is unreadable; P3: forbid it with a hint (Rust did so for the same reason).
    **Status:** open; staged as §914 (`>>>=` still lexed, `crates/1-frontend/axle_lexer/src/token.rs:282`).

---
## 4. The target syntax — "clean Axle"

The remedies above assemble into **fourteen decisions** (D1–D14). Each is referenced to the
anomaly it closes.

### 4.1 The decisions

| # | Decision | Closes | Summary |
|---|----------|--------|---------|
| **D1** | `let` / `var` for bindings; `let mut` removed | 3.1 | `var` = reassignable, one point and that's all. Write-through mutability is no longer a matter of the binding |
| **D2** | `mut` means only one thing: "the callee writes through" | 3.1 | One meaning for parameters and receiver; unified ABI (in-out always by address) → E0792/E0793 removed |
| **D3** | `extends` / `implements` instead of the `:`-list; `@repr(i8)` for an enum's backing type | 3.2 | `:` reduced to "of type / bounded by" (ascription, generic bounds, labels) |
| **D4** | `impl Trait for Type { methods }` at top level; orphan rule; structural conformance removed; `dyn` mandatory in a dispatch slot | 3.3 | One syntax, one nominal path, the cost of dispatch visible |
| **D5** | Box path = Shared slot: string, `Shared<T>` and movable types boxable; `dyn Trait` fields allowed | 3.3, 3.11 | E0709, E0605, E0001(string) removed; polymorphism no longer has holes |
| **D6** | Bare parameter = read-only *enforced* everywhere (generalisation of E0283); `Shared<readonly T>` for the read-only handle | 3.4 | The default contract becomes real again; the discipline lives at call boundaries |
| **D7** | Primary constructor in the header: `class Point(pub x : i32, pub y : i32)` | 3.13 | Zero assignment boilerplate; `constructor` stays for secondary ones |
| **D8** | One strict `==`, without conversion; `===` removed; `@derive(Eq, Ord, Hashable)` extended to structs and enums | 3.6 | Structural equality derivable everywhere; classes = identity by default |
| **D9** | Collections over any copyable/movable element; `ArrayList<Point>` legal | 3.10 | End of E0604/E0761 for the legitimate cases |
| **D10** | One iteration protocol: `fn next(self) : T \| null`; string, ranges and `dyn Iterator` iterable; pairs `(k, v)` over maps | 3.7 | The four E0517 fall; the "first-class range" contradiction disappears |
| **D11** | `if` expression; blocks that yield their last expression; `?:` sugar being phased out | 3.8 | `let level = if (lum > 0.5) 7 else 3;` |
| **D12** | One string-literal spelling + multi-line `"""…"""` | 3.9 | Backticks removed |
| **D13** | Errors: one convention per kind (`get`/`removeAt` → `T \| null`, `set` → `bool`, exceptions = I/O/parse); `catch` without a type; `rethrow` | 3.5 | The stdlib stops mixing three modes |
| **D14** | Lambda captures: any type with a copy protocol (`string`, enums, derived structs) + explicit `move`; capture of `self` via `Shared` | 3.12 | The ordinary closure finally compiles |

**Status of the decisions (2026-11-29, one line each; evidence in the sections above):**

| D | Status | Evidence |
|---|---|---|
| D1 | Done | commit `472710305`; `ERR_LET_MUT_IS_VAR` (`messages.rs:373-375`) |
| D2 | Open: E0792/E0793 still emitted | ledger I-21 (`features.md:1503`); `error/msg/unsupported.rs:68-76` |
| D3 | Partial: `extends` parsed; `:` now means "implements" (§866); `implements` keyword and `@repr` absent | `declarations/structs/mod.rs:33`; `features.md:166` |
| D4 | Partial: top-level `impl` and orphan check built; structural conformance open; `dyn` decided as a no-op marker (§498) | `hir_builder/passes/lower_decls.rs:175`; `stdlib_class/instantiate/bounds.rs:126-161`; `features.md:1425` |
| D5 | Open: E0709 and E0605 still emitted | §83 (`features.md:570-630`) |
| D6 | Partial: E0283 generalisation delivered (samples); `Shared<readonly T>` open | samples under `tests/samples/compile_fail/ownership/`; §909 |
| D7 | Open: no parser support | §907 |
| D8 | Superseded: `===` kept as identity (§582); `@derive(Eq, Hashable)` on struct and enum delivered | §582 (`features.md:3295-3323`); §908 |
| D9 | Premise false (`ArrayList<Point>` accepted); E0604 kept for resource-holding elements | `stdlib_class/instantiate/bounds.rs`; `.claude/roadmap/object-sharing.md:203` |
| D10 | Partial: ranges first-class (0.24.0); E0517 on strings and the dual protocol still present | `CHANGELOG.md:46`; `error/msg/flow.rs:370`; `collections/collections.axle` |
| D11 | Open, decided (§869); the ternary is still parsed | `features.md:208`; `expressions/infix.rs:48` |
| D12 | Open: the backtick still lexes as a string | `crates/1-frontend/axle_lexer/tests/literals.rs:125-139`; ledger I-13 |
| D13 | Partial: `get` and `set` delivered; `removeAt` still throws; no `rethrow` | `collections/arraylist.axle:222,270,322`; ledger I-17, I-18 |
| D14 | Open: E0700 and E0731 still emitted; no `move` keyword | `error/msg/unsupported.rs:23,32`; §3.5 (`features.md:1061-1076`); I-23 |

Leftovers P2 (3.15): one field separator (`;`), local `const`, nested types, `break outer;`,
or-patterns with homogeneous bindings, named arguments reorderable among themselves, checked
overflow in debug, unified `.length`, the rounding family `.round/.floor/.ceil/.trunc`, `ToString`
on primitives via the impls. Ledger status: §913 (local `const`), §914 (nested types, or-patterns,
`>>>=`), §512 (`.length`), §912 (rounding), I-12, I-16, I-21 and §15.5 (PROP-029) for the others.

### 4.2 The "one token, one meaning" charter

Current state → target:

| Token | Current meanings | Target meanings |
|-------|------------------|-----------------|
| `:` | 11 (ascription, return, params, supertypes, enum backing type, bounds, super-trait, impl, visibility, tuple labels, annotation args) | 3 (ascription incl. return/params/labels, generic bounds, named args) |
| `mut` | 2 channels (binding vs write-through) × 3 positions | 1 ("writes through", params/receiver) |
| `let` | 1 (+ the `let mut` variant) | 1 (immutable binding), `var` (reassignable) |
| `own` | 3 coherent positions (expression, param, receiver) | unchanged — already good |
| `=>` | 4 (match, match type, impl arms, lambda) | 2 (match, lambda) |
| `!` | 4 (`!x`, `!=`, `!is`, error set) | 4 unchanged + a spacing rule in type position |
| `==`/`===` | 2 operators, `==` converting | 1 strict operator |
| `::` | 4 coherent (static, module, variant, associated) | unchanged |
| `.` | instance members | unchanged |
| `..` / `..=` | range + struct spread | unchanged (Rust parity) |
| `@` | annotations | unchanged (+`@repr`) |
| string literals | 2 synonymous spellings | 1 spelling + `"""` |

**Status (2026-11-29):** `let mut` is refused and `var` exists (D1); the `=>` impl-arm sense is
refused inside a trait body (`trait_decl.rs:69-79`), so that use of `=>` is gone; the other rows
are the status of the decisions above. The other counts were not re-measured.

### 4.3 The example program, before / after

**Before (tour, section Top-level declarations, transcribed):**

```axle
use std::collections::ArrayList;

fn add(a : i32, b : i32) : i32 {
    return a + b;
}

class Counter {
    value : i32;
    constructor(initial : i32) {
        self.value = initial;
    }
    pub fn bump(self, delta : i32) : i32 {
        return self.value + delta;
    }
}

trait Greeter {
    fn greet(self, name : string) : string;
}

@derive(Eq, ToString)
class Point {
    x : i32;
    y : i32;
    constructor(x : i32, y : i32) {
        self.x = x;
        self.y = y;
    }
}

enum Shape {
    Circle(i32),
    Rect(i32, i32),
    Empty,
}

trait Doubler {
    fn double(self) : i32;
    fn triple(self) : i32;
    impl i32 : Doubler {
        double => self * 2,
        triple => self * 3,
    }
}

class Sprite : Node, Renderable, Serialisable { … }

enum Level : i8, Area { … }
```

**After (target D1–D14):**

```axle
use std::collections::ArrayList;

fn add(a : i32, b : i32) : i32 {
    return a + b;
}

class Counter(initial : i32) {            // D7 : primary constructor
    value : i32;
    fn bump(self, delta : i32) : i32 {    // D7 : no self.x = x to write
        return self.value + delta;
    }
}

trait Greeter {
    fn greet(self, name : string) : string;
}

@derive(Eq, ToString)
class Point(pub x : i32, pub y : i32) { … }   // D7 + D8
 
enum Shape {
    Circle(i32),
    Rect(i32, i32),
    Empty,
}

trait Doubler {
    fn double(self) : i32;
    fn triple(self) : i32;
}

impl Doubler for i32 {                     // D4 : top level, normal methods
    pub fn double(self) : i32 { return self * 2; }
    pub fn triple(self) : i32 { return self * 3; }
}

class Sprite extends Node implements Renderable, Serialisable { … }  // D3

@repr(i8) enum Level implements Area { … } // D3

// --- usage ---------------------------------------------------------------
let name = "Ada";                          // D1 : immutable
var count = 0;                             // D1 : reassignable
count += 1;

let greet = (x : i32) => "hi ${name} ${x}";   // D14 : string captured

let s : Shape = Shape::Rect(4, 5);
let area = match s { Shape::Rect(w, h) => w * h, Shape::Empty => 0, _ => 0 };
let level = if (area > 10) 2 else 1;       // D11 : if-expression

let p1 = Point(1, 2);                      // D7 : `new` no longer required* (option)
let p2 = Point(1, 2);
if (p1 == p2) { … }                        // D8 : derived structural ==
let seen : HashSet<Point> = new HashSet<Point>();   // D9 : collections of structs

fn total(bufs : ArrayList<Buf>) : i32 { … } // D9/D6 : visible, enforced contract
```

\* Note: keeping `new Point(1, 2)` remains possible; the form without `new` is optional
(Swift/Rust do not have it, Kotlin does) — to be decided according to the team's taste; it changes
nothing else.

**Status of the example (2026-11-29):** the "before" listing is the 0.23 transcript. In the "after"
listing, `impl Doubler for i32` (D4) is the built form; `class Point(pub x : i32, …)` (D7, §907),
`extends … implements …` and `@repr(i8)` (D3), `share readonly` (D6, §909), the form `Point(1, 2)`
without `new` (optional, not staged) and `let greet = … "${name}"` with a `string` capture (D14) are
not built. The `if` expression (D11, §869) is not built.

**Ownership, before / after (unchanged where it is already good):**

```axle
struct Buf { pub data : i32[]; pub len : i32; }

fn keep(own b : Buf) : i32 { return b.len; }

let a = Buf { data: [1, 2, 3], len: 3 };
let k = keep(copy a);      // unchanged — the struct gestures are already visible
let last = keep(own a);    // unchanged

// What changes:
fn hit(e : Enemy) { e.hp -= 1; }   // BEFORE: writes the caller silently
                                   // AFTER (D6): refused — write `mut e`
                                   // Status: already refused by E0283 (see 3.4)
let s = share readonly Cache();    // D6 : read-only handle — not built (§909)
```

**Iteration, before / after:**

```axle
// BEFORE: for (i of 0..s.length)   (string not iterable, E0517)
//         let r = 0..n; for (i of r)   (refused, E0517 — allowed since 0.24.0, CHANGELOG.md:46)
for (c of "axle") { … }            // D10 : char by char (not built, E0517 still emitted)
let r = 0..n;
for (i of r) { … }                 // D10 : ranges really first-class (built in 0.24.0)
for ((k, v) of map) { … }          // D10 : pairs (not built)
```

**Errors, before / after:**

```axle
// BEFORE
try { xs.removeAt(5); } catch e : IndexOutOfBoundsException { println("boom"); }

// AFTER (D13)
let v = xs.removeAt(5) ?? empty;   // null when absent — no exception for an index (not built: removeAt still throws)
```

---
## 5. Migration plan

The principle: **add first, remove by edition**. Rust has demonstrated the mechanism (coexisting
editions, lint + codemod); C# did it with `LangVersion`. None of the remedies above requires an ABI
change, except D2 (unified in-out ABI), which is local.

| Phase | Content | Compatibility |
|-------|---------|---------------|
| **0 — Tooling** | Two-line move diagnostics (E0501 points at the move *and* the use), `--emit=ownership`, `///` docs | None |
| **1 — Additive** | `var` (exact alias of `let mut`), `extends`/`implements` accepted alongside the `:`-list, top-level `impl Trait for Type`, `if`-expression, `@derive` on struct/enum, `"""`, local `const`, `break outer;`, homogeneous or-patterns, iterable string, `Seq<T>` (`next()->T \| null`) alongside the two protocols, extended captures, `Shared<readonly T>`, collections over derivable types | None (everything is additive) |
| **2 — Lints + codemod** | `axle fix`: `let mut`→`var`, `:`-list→`extends/implements`, impl-in-trait→top-level, `===`→`==`, `[...xs]`→`copy xs`, `removeAt`-try→`??`. `deprecated-syntax` lints enabled per crate | None |
| **3 — Next edition** | Removal in the new edition (`axle.toml`: `[language] edition = "next"`): `let mut`, `===`, `:`-list, impl-in-trait, throwing `removeAt`, structural conformance, backticks, `?:` | Breaking by edition choice, never in a patch |
| **4 — Stdlib** | Error convention per kind (D13), unified `.length`, renamed rounding, map pairs — versioned with 0.24 | Major SemVer |

**Status (2026-11-29):** `var` is in place (phase 1, D1). Top-level `impl Trait for Type` is in
place (phase 1, D4). `extends` is parsed; `implements`, `@repr`, `if`-expression, `"""`, local `const`
(§913), `break outer;` (I-12), or-patterns (§914), iterable string, `Seq<T>` and `Shared<readonly T>`
(§909) are not built. Phase 0: `--emit=ownership` (§910) is not built.

Points of vigilance:
- D6 (generalised E0283) is the only fix that **breaks existing code that looks correct** (functions
  that wrote through a class parameter without `mut`). The codemod proposes `mut` automatically; this
  is intended: that code cheated on the documented contract.
  **Status:** this part of D6 is delivered (§3.4 status), so this breakage is already in the 0.24
  behaviour; the codemod is not verified.
- D4 removes structural conformance: audit codebases with `--emit=hir` / a lint "structural conformance
  detected" in phase 1 to list the sites that depend on it.
- D2: the new unified in-out ABI must be serialised in the FFI mangling (see the page *FFI dimensions* —
  add an `inout` tag).

---

## 6. Prioritisation

| Fix | Ergonomic impact | Compiler effort | Compat risk | Priority |
|-----|------------------|-----------------|-------------|----------|
| D1+D2 (`var`, `mut` with one meaning) | Very high | Low–medium | Low (phase 1 alias) | **P0** |
| D3 (`extends`/`implements`, `@repr`) | Very high | Low | Low | **P0** |
| D4 (`impl Trait for Type`, orphan, mandatory dyn) | Very high | Medium | Medium | **P0** |
| D8 (strict `==`, `===` removed, derive struct/enum) | Very high | Medium | Medium | **P0** |
| D6 (generalised E0283, `Shared<readonly T>`) | High | Medium | Medium (code that cheated) | **P0** |
| D5 (box path, `dyn` fields, E0605) | High | Medium | None | **P1** |
| D9 (collections × structs) | Very high | Medium | None | **P1** |
| D10 (single iteration + string/ranges/dyn) | High | Medium | Medium | **P1** |
| D13 (stdlib error convention) | High | Low (API) | Medium (SemVer) | **P1** |
| D11 (if-expression, value blocks) | Medium | Low | None | **P1** |
| D12 (strings) | Medium | Low | None | **P1** |
| D14 (lambda captures) | Medium | Low | None | **P1** |
| D7 (primary constructor) | High | Low | None | **P1** |
| Leftovers 3.15 (local const, break label, single `;`, debug overflow, `.length`, rounding…) | Medium | Low | Low | **P2** |

**Status (2026-11-29):** the priorities were not re-ranked. D1 is done, D6 is half done, D8 is
superseded by §582 (see the decision status in section 4.1).

If only one thing were to be done before everything else: **D6**. Closing the hole of the read-only class
parameter is the prerequisite of trust for the whole inferred ownership model — without an enforced
default contract, invisibility is no longer a convenience, it is a debt.

**Status:** the class-parameter part of D6 is closed (§3.4 status); what remains of D6 is
`Shared<readonly T>` (§909), so the sentence now refers to that remaining part.

---
## Annex A — Inventory of the overloads noted

| Token | Occurrences recorded in the documentation (v0.23) |
|-------|---------------------------------------------------|
| `:` | ascription (`let x : T`), return, parameters, class supertypes (base+traits), enum backing type + traits, generic bounds `<T : B>`, super-trait, impl target, `pub(...)` visibility rungs, tuple labels `(w: i32)`, named annotation args |
| `=>` | `match` arms, `match type` arms, `impl` table arms, lambda |
| `!` | negation, `!=`, `!is`, error-set separator |
| `=` | assignment, enum discriminant (`Red = 5`), field default (`= 0.5`), const initialiser |
| `..` | exclusive range, struct spread (`..dull`), array spread (`[...xs]`) |
| `*` | multiplication, dereference (`*x = …` in E0004) |
| `@` | `@derive`, `@link`, `@vectorize`, `@unroll`, `@float`, `@target` |
| prefix verbs | `copy`, `own`, `share`, `unshare`, `downgrade`, `upgrade`, `drop` — 7 movement words (coherent among themselves, but to be documented together) |

## Annex B — Diagnostics touched by the remedies

| Code | Recorded in the doc | Fix that removes or transforms it |
|------|---------------------|-----------------------------------|
| E0004 | write through an immutable binding | D1 (requalified: becomes a lint/hint under `var`) |
| E0027 | `.` on a static member | kept |
| E0033 | second class in the `:` list | D3 (becomes syntactically impossible) |
| E0283 | read-only enforced (self, struct) | D6 (generalised to classes/arrays) |
| E0501/E0506/E0513 | use-after-move/drop, borrow that leaks | phase 0 (two-line diagnostics + `--emit=ownership`) |
| E0517 | not iterable (string, range in a variable, `T \| null`, dyn iterator) | D10 |
| E0601 | unsatisfied bound | kept |
| E0604/E0761 | collection element refused | D8 + D9 |
| E0605 | trait with no implementer in a slot | D5 |
| E0606 | structural conformance + default | D4 (conformance removed) |
| E0700/E0701 | lambda `self` / async block | D14 / kept (no async block, accepted) |
| E0719 | wrong consumption verb (`join`/`await`) | kept |
| E0720 | non-constant initialiser | kept |
| E0740 | reference field not assigned | kept (good rule) |
| E0745 | non-reordering label | 3.15.9 (reordering among named args) |
| E0761 | `==` on aggregate | D8 |
| E0772 | `===` type mismatch | D8 (operator removed) |
| E0774 | constructor ambiguity | kept |
| E0776 | class pattern on struct | 3.15.7 |
| E0780/E0783/E0784 | refusal of the impl-in-trait mechanism | D4 (mechanism replaced) |
| E0792/E0793 | `mut` struct param not first class | D2 (unified ABI) |
| E0794/E0795/E0796 | struct gestures `copy`/`own` | kept (good design) + `copy` generalised (3.4.5) |

**Status (2026-11-29, checked by grep of the emitting sites, not by running the compiler):**
still emitted: E0004 (`crates/2-sema/axle_sema/src/error/msg/name.rs:118-123`), E0033
(`error/msg/oop.rs:28`), E0605 (`error/msg/oop.rs:57`), E0709 (`error/msg/unsupported.rs:111`),
E0517 (`error/msg/flow.rs:370`), E0700 and E0731 (`error/msg/unsupported.rs:23,32`), E0780
(`error/msg/trait_binding.rs:40`), E0783 and E0784 (`trait_binding.rs:60,67`), E0606 (`error/msg/oop.rs:42`),
E0792 (`error/msg/unsupported.rs:69`), E0793 (`error/msg/ownership.rs:50,57`, raised by
`hir_checks/ownership/mut_struct.rs`), E0720 (`error/msg/globals.rs:10`), E0740 (`error/msg/flow.rs:383`),
E0774 (`error/msg/oop.rs:357`), E0776 (`error/msg/flow.rs:276`), E0772 (`===` still lexed), E0761 (§582, `equals` required). Live
per the catalogue: E0794 (`.claude/docs/errors/catalogue.md:206`). Not re-checked: E0601, E0719, E0795, E0796.

## Limits of this review

- The review rests exclusively on the public documentation of v0.23.0 (pages listed in 1.1);
  no program was compiled. An implementation behaviour may differ from a wording of the docs — the
  citations are nevertheless exact and can be located.
- The pages not covered here (SIMD, optimisations, detailed FFI, internals, full stdlib reference)
  touch the *surface syntax* little; their annotations (`@vectorize`, `@link`) are included in the
  annexes.
- The proposals D1–D14 are a coherent target, not a monolith: each decision can be adopted on its own,
  in the order of the prioritisation table.

## Limits / Uncabled

Rows are the items of the review that are not delivered at 2026-11-29, with the state the grep or the
ledger shows.

State legend: **Uncabled** = no ledger entry and no code path; **Unwired** = code exists but nothing reaches it;
**Not finished** = partly built; **Not started** = nothing built.

| Item | State | Where it would plug in | Ledger |
|---|---|---|---|
| D2 — `mut` one meaning; E0792/E0793 and unified in-out ABI (3.1, 3.15.12) | Not finished | `crates/2-sema/axle_sema/src/hir_checks/ownership/mut_struct.rs`, `error/msg/unsupported.rs:68-76` | I-21 (`features.md:1503`) |
| D3 — `implements` keyword and `@repr(i8)` on enums (3.2) | Not started | `crates/1-frontend/axle_parser/src/declarations/structs/mod.rs:33` (`extends` is built), enum declaration parser | §866 (`features.md:166`) covers `:` = implements only |
| D4 — structural conformance removed (3.3 item 3) | Not finished | `crates/2-sema/axle_sema/src/hir_builder/stdlib_class/instantiate/bounds.rs:126-161` | §498 (`features.md:1425`, conflicting decision) |
| D4 — mandatory `dyn` in a dispatch slot (3.3 item 4) | Uncabled | conflicts with the decided no-op marker; needs a decision | §498 (conflict) |
| D5 — trait-typed fields, E0709/E0605, box path (3.3 item 5-6, 3.11) | Not started | `crates/2-sema/axle_sema/src/hir_checks/traits/trait_field_gate.rs` | §83 (`features.md:570-630`) |
| D6 — `Shared<readonly T>` / `share readonly` (3.4 leak 4) | Not started | `crates/2-sema/axle_sema/src/hir_checks/ownership/receiver_mut.rs`, the handle type | §909 (staged) |
| `--emit=ownership`, `strict-ownership` lint, two-line E0501 (3.4 remedy 2-3) | Not started | `crates/6-tools/axle_cli/src/commands/`, `crates/2-sema/axle_sema` flow labels | §910 (staged) |
| One copy verb `copy x` for every copyable type (3.4 remedy 5, 3.14) | Not started | `crates/1-frontend/axle_parser/src/expressions/ownership_verb.rs`, `hir_builder/expr/mem/` | §911 (staged) |
| D7 — primary constructor `class P(pub x : i32)` (3.13) | Not started | `crates/1-frontend/axle_parser/src/declarations/structs/class.rs`, synthesised ctor in sema | §907 (staged) |
| D8 — `===` removal (3.6 remedy 1) | Uncabled | rejected by §582 (`features.md:3295-3323`); decisions register row | §908 (staged, docs) |
| D8 — `Ord` derive on struct/enum (3.6 remedy 3) | Not finished | `crates/1-frontend/axle_parser/src/messages.rs:259-260` (`ERR_DERIVE_VALUE_TRAIT`) | §582 (`features.md:3295-3323`, open 🟡) |
| D8 — strict `==` on tuples and `T[N]` (3.6 remedy 2) | Not finished | `crates/2-sema/axle_sema/src/hir_builder/expr/binary/cmp.rs` | §582 (open part) |
| D10 — single protocol, `hasNext`/`nextSlot` removed (3.7 remedy 1) | Not started | `crates/5-stdlib/axle_stdlib/axle/collections/collections.axle` | I-11 (`features.md:1495`) |
| D10 — string iterable, E0517 removed (3.7 remedy 2) | Not started | `crates/2-sema/axle_sema/src/error/msg/flow.rs:370` | I-11 |
| D10 — `dyn Iterator` iterable (3.7 remedy 4) | Not started | `tests/samples/compile_fail/loops/for_of_trait_typed_iterator.axle` | I-11 |
| D10 — pairs over maps `for ((k, v) of map)` (3.7 remedy 5) | Uncabled | `crates/5-stdlib/axle_stdlib/axle/collections/hashmap.axle` | none (the ledger has no map-pairs entry) |
| D11 — `if` expression, ternary retired (3.8) | Not started | `crates/1-frontend/axle_parser/src/expressions/infix.rs:45` | §869 (`features.md:208`, decided) |
| D12 — one string spelling, `"""` (3.9) | Not started | `crates/1-frontend/axle_lexer/src/token.rs`, `crates/1-frontend/axle_lexer/tests/literals.rs:125-139` | I-13 (`features.md:1497`) |
| D13 — `removeAt` returns `T \| null` (3.5) | Not finished | `crates/5-stdlib/axle_stdlib/axle/collections/arraylist.axle:322` | I-17 |
| D13 — `catch` without a type, `rethrow` (3.5 remedies 2-3) | Not started | `crates/1-frontend/axle_parser` catch clause | I-18 |
| D14 — lambda captures of `string` and `self`, `move` (3.12) | Not started | `crates/2-sema/axle_sema/src/hir_builder/expr/ctrl/lambda_capture.rs`, `error/msg/unsupported.rs:23,32` | §3.5 (`features.md:1061-1076`), I-23 (`features.md:1504`) |
| Field separator `;` only (3.15.1) | Not started | `crates/1-frontend/axle_parser/src/declarations/structs/mod.rs:95` (`parse_field_separator`) | §15.5, PROP-029 (`features.md:1144-1169`) |
| Local `const` (3.15.2) | Not started | `crates/1-frontend/axle_parser/src/messages.rs:383`, `statements/mod.rs` | §913 (staged) |
| Nested types E0705, or-pattern bindings E0001, `>>>=` (3.15.3, 5, 18) | Not started | `error/msg/unsupported.rs:96,103`, `error/msg/flow.rs:284`, `crates/1-frontend/axle_lexer/src/token.rs:282` | §914 (staged) |
| Labelled `break` / `continue` (3.15.4) | Not started | loop parser and lowering | I-12 (`features.md:1496`) |
| Named arguments reorder among themselves, E0745 (3.15.9) | Not started | call lowering | I-16 (`features.md:1500`) |
| Debug-build overflow checks (3.15.11) | Not finished | the intent methods `wrappingAdd`/`checkedAdd` are built (`crates/2-sema/axle_sema/src/error/msg/integer_intent.rs`); debug checks are not | §872 (`features.md:3732`, the `+ - *` overflow family; debug-build checks not named there) |
| `///` and `axle doc` (3.15.14) | Not finished | `///` accepted (`skip_doc_comments`, `crates/1-frontend/axle_parser/src/declarations/structs/class.rs`); `axle doc` not verified | Uncabled |
| `@derive` on a generic struct or enum (3.15.17) | Not started | `crates/1-frontend/axle_parser/src/messages.rs:257-258` (`ERR_DERIVE_ON_GENERIC_VALUE`) | §1003 (`features.md:4118`, value types; generics not named there) |
| Size and naming family `.length` vs `.size()` (3.14) | Not started | `crates/5-stdlib/axle_stdlib/axle/collections/arraylist.axle:72` | §512 (`features.md:3251`) |
| Rounding family `floorToInt`/`ceilToInt`/`truncToInt` (3.14) | Not started | `crates/5-stdlib/axle_stdlib/axle/numeric/math.axle:368-383` | §912 (staged) |
| Migration codemod `axle fix` and `deprecated-syntax` lints (5, phase 2) | Not started | none yet | Uncabled |
| Edition mechanism `[language] edition = "next"` (5, phase 3) | Not started | `axle.toml` manifest reading | Uncabled |

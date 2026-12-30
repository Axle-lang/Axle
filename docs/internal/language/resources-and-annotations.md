# Resources and container hints

**What.** The annotations a program may write, and the two that change what the compiler does for a resource or a container: the `Closeable` trait, whose `close()` it insists on, and `@upsert`, which names the parts a container's methods play.

**Why.** A forgotten `close()` leaks a handle, and a keyed container written the ordinary way hashes and probes its key twice. **How to read it.** The vocabulary first, then the two mechanisms.

| Question | File | Entry point |
|---|---|---|
| Which names and sites exist | `crates/2-sema/axle_sema_lowering/src/hir_builder/annotation/vocabulary.rs` | `SPECS`, `STDLIB_SPECS` |
| Loop annotations | `crates/1-frontend/axle_parser/src/statements/mod.rs` | `parse_loop_annotation` |
| The release check | `crates/2-sema/axle_sema_passes/src/hir_checks/ownership/closeable_check.rs` | [`closeable.md`](../sema/checks/closeable.md) |
| The fused probe | `crates/2-sema/axle_sema_passes/src/hir_passes/idioms/upsert_idiom/` | `roles.rs`, `recognise.rs` |

## The annotations a program may write

**An annotation never changes the value a program computes.** A property a caller can notice is a modifier or part of the signature ([`declarations.md`](declarations.md)).

| Annotation | Written on | What it states |
|---|---|---|
| `@inline(always \| never)` | a function or method | fold into every caller, or never |
| `@heat(cold)` | a function or method | runs rarely: keep it out of line |
| `@float(fast \| strict \| contract)` | a function or method | floating-point mode |
| `@link(symbol = "…")` | a function, a foreign function | the symbol it binds to |
| `@layout(packed)` | a class or struct | no padding in an `extern` record |
| `@target(os = …, arch = …)` | any declaration, method or `extern` block, never a field | compile only for matching targets |
| `@derive(Trait, …)` | a class, struct or enum | synthesise trait impls ([`traits-and-generics.md`](traits-and-generics.md)) |
| `@upsert("role")` | a method | its part in a lookup-then-update, below |
| `@vectorize`, `@vectorize(disable)`, `@vectorize(width: N)`, `@unroll(N)` | a `for`, `while` or `do` loop | loop hints, one per loop |

`@wait(parks)` is the standard library's own, on a native; a program that writes it gets E0011.

| Refusal | Code |
|---|---|
| a name outside the vocabulary, or a wrong or missing word or field | E0011 |
| a known annotation on a site it does not concern | E0012 |
| a repeated or contradictory one, or arguments on a marker | E0001 |

The engine behind the table is [`annotations.md`](../overview/kernels/annotations.md). Guard: `crates/2-sema/axle_sema_lowering/src/hir_builder/pre_passes/annotation_check_tests.rs`.

## Resources that must be released

`Closeable` is a **reserved trait name**, and `close` the reserved name of its
release. A class that declares it owns
something the compiler insists is released:

```axle
// Declared once, in the runtime:
trait Closeable {
    fn close(self) : void ! IOException;
}

class Pipe : Closeable {
    fd : i64;
    fn close(self) : void ! IOException { }
}
```

**A local of such a type must be released on every path where its life ends:** each `return`, each `break` / `continue` that leaves its block, and the end of its block.

```text
let p = open();           p: held
if (c) { p.close(); }     then: released   else: held
                          join: held  ──► E0511 at the end of p's block
```

| Counts as a release | |
|---|---|
| `p.close();` | |
| `defer p.close();` | |
| `try (p : T = init) { … }` | |
| returning `p`, including as the implicit tail | |
| passing `p` to an `own` parameter | |
| storing `p` into a field, a slot, a pointee or a struct literal field | |

A variable declared without a value or at `null`, or set back to `null`, holds nothing to close until it is given a resource; `if (p != null) { p.close(); }` closes it on every path.
A `close()` on one branch, or inside a loop that may run zero times, leaves the other path open and is **E0511**.
Passing `p` to a borrowed or `mut` parameter releases nothing.

| Binding | Tracked? | Why |
|---|---|---|
| a `let` or `const` the author named | yes | |
| an `own` parameter | yes: the callee closes it on every path | the caller handed the duty over |
| a borrowed parameter | no | the caller that passed it closes it |
| a local bound to a call that may return a view of its argument (an accessor returning a `Closeable` field) | no | the holder owns it |
| a compiler-named temporary, a `for … of`, `match` or `catch` binder | no | another owner keeps the storage |
| a stdlib handle class with a registered teardown | no | the compiler tears it down |
| `Shared<T>`, `Weak<T>` | no | the count is balanced for you |

A throw is not a path the check follows, so a `close()` after a call that may throw is accepted;
`try (…)` covers that case.

Standard-library handle classes get their scope-exit teardown from a *different* method —
`__release`, which frees the native box behind the handle and which only the compiler names
([`../runtime/lang.md`](../runtime/lang.md)).

`close()` releases the resource this check is about, and stays idempotent.

Guard: `tests/samples/compile_fail/ownership/resource_local_not_released.axle` and `resource_released_on_one_branch_only.axle` in the same folder.

Reserved means the compiler holds both names: they are part of the language, not
of the library that declares them. Declare the trait to opt a type in; there
is no way to nominate a different one.

## Telling the compiler what a container's methods do

A keyed container written the ordinary way is asked for the same key twice:

```axle
let c = counts.getOrDefault(word, 0);
counts.put(word, c + 1);
```

hashes `word` twice, walks the probe chain twice, compares the key twice. A
container can say which of its methods do what, and the compiler then spends one
probe where the source spent two:

```axle
@upsert("probe")      fn find(self, key : K) : i64
@upsert("slot_read")  fn at(self, slot : i64, fallback : V) : V
@upsert("slot_write") fn store(mut self, slot : i64, value : V) : void
@upsert("lookup")     fn read(self, key : K, fallback : V) : V
@upsert("insert")     fn write(mut self, key : K, value : V) : void
```

A role says **which** method plays a part. The pair the compiler rewrites is a `lookup` followed by an `insert`, and it emits the other three:

```text
let c = m.getOrDefault(k, 0);      let s = m.probe(k);
…inert statements…           ──►   let c = m.slot_read(s, 0);
m.put(k, c + 1);                   …inert statements…
                                   if present { m.slot_write(s, c+1) } else { m.insert(k, c+1) }
```

(The method names above stand for whichever methods carry the roles.)

| Claim | Who holds it |
|---|---|
| `"slot_read"` and `"slot_write"` leave a taken slot addressing what it addressed | **proven** (`slot_preserving.rs`): either one that could move the container's geometry declines it |
| the methods have the signatures the rewrite calls them with | **proven**: arity and types, and the slot parameter is read off the body, so `(value, slot)` is refused rather than crossed |
| `"probe"` names the slot `"lookup"` would have read | the author's, unchecked |
| `"lookup"` and `"probe"` mutate nothing observable | the author's, unchecked |
| `"slot_write"` writes an *occupied* slot | the author's, unchecked |

The proven one is the one whose failure is memory corruption rather than a wrong
number: a slot index survives the fused sequence, so a `slot_write` that rehashed
would write into a freed buffer. Declare all five and the pair fuses — if the
proof holds; declare none and nothing changes. The names are yours: the compiler
reads the roles.

`std::collections::HashMap` carries them already, so the idiom above costs one
probe with no change to your code — and, because the copy of a stored key is
emitted on the insert branch alone, one copy per *distinct* key rather than one
per update.

The two calls need not be adjacent. A statement may sit between them as long as it can transfer control nowhere and mentions neither the container nor the key: a branch on the looked-up value, typically (`inert.rs`). Anything else is left exactly as written.

The pass and its whole-program proofs are in [`slot-preserving.md`](../sema/analyses/slot-preserving.md). Guard: `crates/2-sema/axle_sema_passes/src/hir_passes/idioms/upsert_idiom/tests.rs`.

## See also

- [`../language.md`](../language.md) — the language spec index
- [`declarations.md`](declarations.md) — Declarations
- [`types.md`](types.md) — Types
- [`classes-and-structs.md`](classes-and-structs.md) — Classes and structs
- [`traits-and-generics.md`](traits-and-generics.md) — Traits, `match type`, and `@derive`

## Diagnostics at a glance

| Form | Meaning | Diagnostic | Sample (under `tests/samples/`) |
|---|---|---|---|
| a `Closeable` local some path ends without closing or handing on | the resource leaks on that path | E0511 (`closeable_not_closed`) | `compile_fail/ownership/resource_local_not_released.axle`, `compile_fail/ownership/resource_released_on_one_branch_only.axle` |
| `@upsert("…")` with a word the language does not have | the fusion was asked for and cannot be read | E0001 (`malformed_upsert_role`) | none; the five words are `UpsertRole::from_word` in `crates/0-base/axle_hir_core/src/verdict/class/upsert.rs` |

`std::collections::HashMap` declares all five roles (`crates/5-stdlib/axle_stdlib/axle/collections/hashmap.axle`), which is what makes the `getOrDefault` / `put` idiom fuse in user code.

## Limits / Uncabled

| Item | State | Where it would plug in |
|---|---|---|
| A `close()` after a call that may throw | Accepted: a throw is not a path the E0511 check follows; `try (…)` closes on it. | `crates/2-sema/axle_sema_passes/src/hir_checks/ownership/closeable_check/flow.rs`, reading the unwind edges `drop_insertion` stamps. |
| A `Closeable` stored in a struct field or a global | Not tracked: only `let` / `const` locals and `own` parameters are; a store into a field hands the duty to the object, whose own `close()` must release it. | `crates/2-sema/axle_sema_passes/src/hir_checks/ownership/closeable_check.rs`, extended to field and global places. |
| A `Shared<T>` of a `Closeable` class | Not tracked: the count is balanced by the compiler. | None. |
| A discarded fallible resource (`open() catch e { … };` as a statement) | Not reported: the only holder is the internal catch temporary, which the check skips. | `crates/2-sema/axle_sema_passes/src/hir_checks/ownership/closeable_check.rs`, reading the catch temporary's obligation from `crates/2-sema/axle_sema_lowering/src/hir_builder/expr/ctrl/catch_expr.rs`. |
| An `@upsert` container whose `slot_read` or `slot_write` is not proven | Left alone without a diagnostic: it keeps its two probes, and the trace records the refusal. | A diagnostic in `crates/2-sema/axle_sema_passes/src/hir_passes/idioms/upsert_idiom/roles.rs`, if a user needs to see the refusal. |

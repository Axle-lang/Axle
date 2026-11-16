# Resources and container hints

**What it is.** Two surface features: `Closeable`, a trait whose `close()` the compiler insists on, and `@upsert`, an annotation that tells the compiler which of a container's methods probe, read a slot or write one. **Why it matters.** A forgotten `close()` leaks a handle, and a keyed container written the ordinary way hashes and probes its key twice. **How to use it.** Implement `Closeable` on a type you own; put `@upsert` roles on a container's methods only when you can prove they match the roles.

## Resources that must be released

`Closeable` is a **reserved trait name**, and `close` the reserved name of its
release — the way `AutoCloseable` is in Java. A class that implements it owns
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

A local of such a type is cleared by a visible `close()` call on it, or by
returning it, including as the implicit tail of a function. Any other local of
such a type that reaches the end of its scope is **E0511**. Parameters are
never checked: the caller that passed the handle in stays responsible for
closing it. So is a local bound to a call that hands back a view of its own
argument — an accessor returning a `Closeable` field — since the holder owns it. Standard-library handle classes get their scope-exit teardown from
a *different* method — `__release`, which hands the registry slot back and which
only the compiler names ([`../runtime/lang.md`](../runtime/lang.md)). `close()`
releases the resource this check is about, and stays idempotent.

Reserved means the compiler holds both names: they are part of the language, not
of the library that declares them. Implement the trait to opt a type in; there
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

A role says **which** method plays a part. Some of what that implies is checked
and some is taken on the author's word, and the split is worth knowing:

| Claim | Who holds it |
|---|---|
| `"slot_read"` and `"slot_write"` leave a taken slot addressing what it addressed | **proven** — the compiler reads both bodies and declines the container if either could move the container's geometry |
| the methods have the signatures the rewrite calls them with | **proven** — arity and types are checked, and which parameter holds the slot is read off the body, so declaring `(value, slot)` is refused rather than crossed |
| `"probe"` names the slot `"lookup"` would have read | the author's, and unchecked |
| `"lookup"` and `"probe"` mutate nothing observable | the author's, and unchecked |
| `"slot_write"` writes an *occupied* slot | the author's, and unchecked |

The proven one is the one whose failure is memory corruption rather than a wrong
number: a slot index survives the fused sequence, so a `slot_write` that rehashed
would write into a freed buffer. Declare all five and the pair fuses — if the
proof holds; declare none and nothing changes. The names are yours: the compiler
reads the roles.

`std::collections::HashMap` carries them already, so the idiom above costs one
probe with no change to your code — and, because the copy of a stored key is
emitted on the insert branch alone, one copy per *distinct* key rather than one
per update.

The two calls need not be adjacent. A statement may sit between them as long as
it calls nothing and mentions neither the container nor the key — a branch on the
looked-up value, typically. Anything else is left exactly as written.

## See also

- [`../language.md`](../language.md) — the language spec index
- [`declarations.md`](declarations.md) — Declarations
- [`types.md`](types.md) — Types
- [`classes-and-structs.md`](classes-and-structs.md) — Classes and structs
- [`traits-and-generics.md`](traits-and-generics.md) — Traits, `match type`, and `@derive`

## Diagnostics at a glance

| Form | Meaning | Diagnostic | Sample (under `tests/samples/`) |
|---|---|---|---|
| a `Closeable` local with no visible `close()` and not returned | the resource leaks at scope exit | E0511 (`closeable_not_closed`) | `compile_fail/ownership/resource_local_not_released.axle` |
| `@upsert("…")` with a word the language does not have | the fusion was asked for and cannot be read | E0001 (`malformed_upsert_role`) | none; the five words are `UpsertRole::from_word` in `crates/0-base/axle_hir/src/program/model/binding.rs` |

`std::collections::HashMap` declares all five roles (`crates/5-stdlib/axle_stdlib/axle/collections/hashmap.axle`), which is what makes the `getOrDefault` / `put` idiom fuse in user code.

## Limits / Uncabled

| Item | State | Where it would plug in |
|---|---|---|
| A `close()` on one branch of an `if` clears the local on the other path too | Not modelled: the E0511 check is structural and does not follow branches. | The branch lattice of `crates/2-sema/axle_sema/src/hir_checks/ownership/flow/`, read by `crates/2-sema/axle_sema/src/hir_checks/ownership/closeable_check.rs`. |
| A `Closeable` stored in a struct field or a global | Not tracked: only locals are. | `crates/2-sema/axle_sema/src/hir_checks/ownership/closeable_check.rs`, extended to field and global places. |
| A discarded fallible resource (`open() catch e { … };` as a statement) | Not reported: the only holder is the internal catch temporary, which the check skips. | `crates/2-sema/axle_sema/src/hir_checks/ownership/closeable_check.rs`, reading the catch temporary's obligation from `crates/2-sema/axle_sema/src/hir_builder/expr/ctrl/catch_expr.rs`. |
| An `@upsert` container whose `slot_read` or `slot_write` is not proven | Left alone without a diagnostic: it keeps its two probes, and the trace records the refusal. | A diagnostic in `crates/2-sema/axle_sema/src/hir_passes/idioms/upsert_idiom/roles.rs`, if a user needs to see the refusal. |

## Uncabled / Unwired

| Page says | Code does | Kind | Evidence |
|---|---|---|---|
| Any local of a `Closeable` type that reaches scope end unclosed is E0511 | A compiler-named temporary and a stdlib handle class with a registered teardown are skipped | wrong | `crates/2-sema/axle_sema/src/hir_checks/ownership/closeable_check.rs` (`check_function`) |
| Only the `if`-branch case is listed as unmodelled | A `close()` only inside a loop body, or a `return local` on one path, also clears the local for the whole body | missing | `crates/2-sema/axle_sema/src/hir_checks/ownership/closeable_check.rs` (`CloseableVisitor`) |

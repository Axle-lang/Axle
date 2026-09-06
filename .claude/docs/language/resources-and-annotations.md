# Resources and container hints

`Closeable` and the release contract E0511 enforces, plus `@upsert` — the annotation that tells the compiler which of a container's methods probe, read a slot, and write one.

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

A local of such a type that reaches the end of its scope without a `close()` —
and without being returned, or handed to a function that consumes it — is
**E0511**. Standard-library handle classes get their scope-exit teardown from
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

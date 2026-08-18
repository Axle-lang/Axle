# C interop, crates, and workspaces

`native fn` / `@link_name` / `ptr<T>` / `unsafe` at the C boundary, and how `axle.toml` packages a crate and resolves dependencies.

## C interop

```axle
@link_name("strlen")
native fn libc_strlen(s : ptr<i8>) : i64;
```

`native fn` declares a foreign function resolved at link time;
`@link_name` pins the exact foreign symbol when it differs from the
Axle-side name.

`ptr<T>` is the FFI bridge and is **unchecked**: dereferencing it or casting `i64 ↔ ptr<T>` is only allowed inside an `unsafe { … }` block (E0707 otherwise), so the raw-pointer surface stays confined and grep-exhaustive. ABI names come from `axle_common::abi`.

## Crates & workspaces

A **crate** is one `axle.toml` package. It builds to a binary (`bin` —
has `main`, the default) or a library (`lib` — exports `pub` items, entry
`src/lib.axle`). The kind is `[package] kind = "bin"|"lib"` (inferred from
whether `src/main.axle` or `src/lib.axle` exists when omitted).

```toml
# app/axle.toml
[package]
name = "app"

[dependencies]
mathx = { path = "../mathx" }   # a path dependency on a sibling lib crate
```

A crate's `pub` top-level items are visible to crates that depend on it;
everything else is crate-private. A dependent reaches them Rust-style —
either bring a name into scope with `use`, or call it by its qualified
path:

```axle
// mathx/src/lib.axle
pub fn triple(x : i32) : i32 {
    return x * 3;
}
// crate-private
fn helper() : i32 {
    return 9;
}

// app/src/main.axle
use mathx::triple;
fn main() : i32 {
    let a : i32 = triple(7);             // via `use`
    let b : i32 = mathx::triple(7);      // qualified, no `use`
    return a + b;
}
```

Each crate keeps its **own namespace**: two crates may each declare a
bare `add` / `Point` without colliding — a dependent disambiguates by the
crate it imports from. Diagnostics: **E0036** when a dependency has no
such item, **E0028** when the item exists but isn't `pub`.

`[workspace] members = ["app", "mathx"]` in a root manifest ties a set of
member crates into one build. `axle build <dir>` compiles the whole crate
graph (dependency-first, cycles rejected) into one binary; each
dependency crate's symbols are mangled (`__axle_crate_<crate>_<item>`) so
nothing clashes at link, while the entry bin's `main` stays `main`.
Scaffold with `axle new <name>` (bin) or `axle new <name> --lib` (lib).

## See also

- [`../language.md`](../language.md) — the language spec index
- [`declarations.md`](declarations.md) — Declarations
- [`types.md`](types.md) — Types
- [`classes-and-structs.md`](classes-and-structs.md) — Classes and structs
- [`traits-and-generics.md`](traits-and-generics.md) — Traits, `match type`, and `@derive`

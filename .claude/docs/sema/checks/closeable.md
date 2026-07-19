# `closeable_check` — E0511

Rejects a local of a `Closeable`-implementing class that goes out of scope without a visible `close()` call. The runtime resource (file descriptor, socket, mutex guard, …) would otherwise leak past the scope boundary.

```axle
fn read_file(path : string) {
    let f = File.open(path);      // Closeable
    let data = f.read();
    // E0511: `f` reaches end of scope without `close()`
}

fn read_file_ok(path : string) {
    let f = File.open(path);
    let data = f.read();
    f.close();                    // OK
}
```

The walker scans every `let` whose static type satisfies `Closeable` (resolved through the stdlib metadata) and clears the binding when it sees either a visible `local.close()` call OR a `return local` (ownership transfer to the caller). Parameters are never tracked — the caller passed the handle in and stays responsible for closing it (the borrowed-handle convention).

## Limits

The check is structural — it does not prove that `close()` runs on every control-flow path. A `close()` inside one arm of an `if` satisfies the walker even if the other arm doesn't reach it. The intent is to catch the obvious leak (never closed at all), not to be a full liveness analysis.

## See also

- `crates/2-sema/axle_sema/src/hir_checks/closeable_check.rs`
- [`../../errors/catalogue.md`](../../errors/catalogue.md) — E0511 detail

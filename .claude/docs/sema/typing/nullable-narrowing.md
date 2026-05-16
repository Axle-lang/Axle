# Nullable narrowing — flow-sensitive

`null_propagate.rs` + `null_scope.rs` — narrows `T?` to `T` when the flow proves it.

## The need

```axle
fn process(x : MyClass?) {
    if (x != null) {
        x.field         // valid: x is T here
    }
    x.field             // error: x is T? here
}
```

## `NullScope`

Stack of scopes, each maps `LocalId → NullabilityState`.

```rust
pub enum NullabilityState {
    Unknown,            // default: full T?
    Narrowed(NotNull),  // after positive check
    DefinitelyNull,     // after `x = null` or negative check
}
```

Push on block entry (then / else / loop body), pop on exit. At join, if one branch says `Narrowed` and the other `Unknown`, the result is `Unknown`.

## Narrowing triggers

- `if (x != null) { /* narrowed */ }`
- `if (x == null) return; /* narrowed after */`
- `?? default` — the left expr stays `T?`, but the result value is `T`
- `x?.field` — gated, `x` stays `T?` after

## De-narrowing triggers

- Re-assigning `x`
- Exiting the narrowing scope
- Call to a fn that could alias `x` (conservative, unless `x` is immutable)

## Limits

- No inter-procedural tracking
- No smart-cast on fields (Kotlin-style) — narrowing a field requires an intermediate local

## See also

- [`assignability.md`](assignability.md) — `T → T?` and `T? → T` rules
- [`../checks/flow-reachability.md`](../checks/flow-reachability.md) — reachability analysis it relies on

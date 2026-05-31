# Flow & reachability — E0001 + E0008 + E0013 + E0021

`hir_checks/flow/` — checks reachability, missing return, break/continue in the right context, non-bool condition.

## Codes

| Code | Trigger |
|---|---|
| E0001 | Missing return at end of non-void function, or non-bool condition in `if` / `while` / `do-while` / `for` |
| E0008 | `break` outside a loop |
| E0009 | Bare `return;` (no value) inside a non-void function |
| E0013 | `continue` outside a loop |
| E0021 | Unreachable code after a terminator (e.g. statements after an unconditional `return`) |

## `flow/reachable_return.rs` — E0001 (missing return)

Walks the CFG. For each non-void function, checks all paths reach a `return` (or `throw` / `panic`). If a path falls off the end without `return`, E0001.

```axle
fn classify(x : i32) : string {
    if (x < 0) {
        return "negative";
    }
    // E0001: missing return for the 'else' path
}

fn classify(x : i32) : string {
    if (x < 0) {
        return "negative";
    }
    return "non-negative";       // OK
}
```

## `flow/break_continue.rs` — E0008 / E0013 (break / continue outside loop)

Tracks `loop_depth` during the walk. A `break` at `loop_depth == 0`
emits **E0008**; a `continue` at `loop_depth == 0` emits **E0013**.
Both `break` and `continue` resolve only against the innermost loop.

## `flow/bool_condition.rs` — E0001 (non-bool condition)

Checks `if (cond)`, `while (cond)`, `do { } while (cond)`, `for (...; cond; ...)` have a `bool` `cond`. No JavaScript-style truthy coercion: `if (0)` and `if ("")` are rejected. The diagnostic shares E0001 with the generic type-mismatch family — splitting into a dedicated code is intentionally deferred (cf. [`../../errors/catalogue.md`](../../errors/catalogue.md) §"E0001 generic catch-all").

## E0021 — unreachable

If a statement appears after `return` / `throw` / a divergent call / an infinite loop without a reachable exit, E0021.

```axle
fn process() {
    return;
    let x = 42;                  // E0021: unreachable
}
```

## `checks/main_present.rs` — no entry point

`hir_checks/main_present.rs` rejects programs that declare no top-level `fn main(): i32` or `fn main(): void`, anchored at the file-start span so the diagnostic renderer always has something to point at. Without it the CLI would compile the source to an object file and fail late with an undefined-`main` linker error.

The check is gated by `AnalyzeOptions::require_main` (default `true`): off for stdlib modules (libraries by construction — the user binary brings its own entry point) and off for the LSP path (mid-edit sources naturally lack `main` and shouldn't drown the diagnostics view).

```axle
// no fn main, no fn at all
class Foo {}                     // E0001: no `main` function defined
```

## See also

- [`exception-and-return.md`](exception-and-return.md) — return type compat (different E0001)
- [`../typing/nullable-narrowing.md`](../typing/nullable-narrowing.md) — reachability use for narrowing
- [`../../errors/catalogue.md`](../../errors/catalogue.md)

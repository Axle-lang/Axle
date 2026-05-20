# Flow & reachability — E0001 + E0008 + E0009 + E0013

`hir_builder/checks/flow/` — checks reachability, missing return, break/continue in the right context, non-bool condition.

## Codes

| Code | Trigger |
|---|---|
| E0001 | Missing return at end of non-void function |
| E0008 | `break` / `continue` outside a loop |
| E0009 | Non-bool condition in `if` / `while` |
| E0013 | Unreachable statement detected (e.g. code after an unconditional `return`) |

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

Trivial: track `loop_depth` during the walk. If `break` / `continue` at `loop_depth == 0`, E0008.

## E0009 — non-bool condition

Checks `if (cond)`, `while (cond)`, `do { } while (cond)` have `bool` `cond`. No JavaScript-style truthy coercion (`if (0)`, `if ("")` rejected).

## E0013 — unreachable

If a statement appears after `return` / `throw` / `panic` / an infinite loop with detected unreachable `break`, E0013.

```axle
fn process() {
    return;
    let x = 42;                  // E0013: unreachable
}
```

## `checks/main_present.rs` — no entry point

`hir_builder/checks/main_present.rs` rejects programs that declare no top-level `fn main(): i32` or `fn main(): void`, anchored at the file-start span so the diagnostic renderer always has something to point at. Without it the CLI would compile the source to an object file and fail late with an undefined-`main` linker error.

The check is gated by `AnalyzeOptions::require_main` (default `true`): off for stdlib modules (libraries by construction — the user binary brings its own entry point) and off for the LSP path (mid-edit sources naturally lack `main` and shouldn't drown the diagnostics view).

```axle
// no fn main, no fn at all
class Foo {}                     // E0001: no `main` function defined
```

## See also

- [`exception-and-return.md`](exception-and-return.md) — return type compat (different E0001)
- [`../typing/nullable-narrowing.md`](../typing/nullable-narrowing.md) — reachability use for narrowing
- [`../../errors/catalogue.md`](../../errors/catalogue.md)

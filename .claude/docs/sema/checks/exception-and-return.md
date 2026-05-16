# `exception_check` + `return_type` — E0005 + return type compat

## `exception_check.rs` — E0005

Walks expressions that throw. If checked exception (`IOException`, `ParseException`, `InterruptedException`, `TimeoutException`), checks it's:
- In a `try { } catch (...)` matching the class (or ancestor)
- Or in a fn whose `throws` clause lists the class

```axle
fn readFile(path : string) : string {
    return open(path).read();   // E0005: open() throws IOException
}

fn readFile(path : string) : string throws IOException {
    return open(path).read();   // OK
}
```

`RuntimeException` and descendants (unchecked) propagate silently.

### Refinement status
Today sema accepts any `throw e` deriving from `Exception` without distinguishing checked/unchecked. Tracking in [`.claude/roadmap/remaining.md`](../../../roadmap/remaining.md) §5.4.

## `return_type.rs` — E0001 return compat

Checks each `return expr` is compatible with the declared return type. Rules via [`../typing/assignability.md`](../typing/assignability.md).

```axle
fn returnsI32() : i32 {
    return 42 as i64;           // E0001 narrowing
}

fn returnsString() : string {
    return null;                // E0001 (string non-nullable)
}
```

## See also

- [`flow-reachability.md`](flow-reachability.md) — E0001 + reachability
- [`../typing/assignability.md`](../typing/assignability.md)
- [`../../errors/catalogue.md`](../../errors/catalogue.md)

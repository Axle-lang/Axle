# `@gpu` annotation

> **STATUS** : SPEC ONLY.

## Surface syntax (proposed)

```axle
@gpu
fn matmul(a: ptr<f32>, b: ptr<f32>, c: ptr<f32>, n: i32): void {
    // kernel body — pure compute
}

fn main(): void {
    let f: Future<void> = gpu_enqueue(matmul, a, b, c, 1024);
    f.await();
}
```

Two modes:
- **Direct call** from CPU → synchronous launch, blocks
- **`gpu_enqueue(fn, args…)`** → returns `Future<T>`, kernel runs async on a GPU worker

The synchronous form is mostly a convenience — a thin wrapper over `gpu_enqueue(...).await()`.

## Compatibility

| Construct | Backed by | Returns |
|---|---|---|
| `spawn fn(...)` | OS thread (shipped) | `Future<T>` |
| `gpu_enqueue(fn, ...)` | GPU worker (spec) | `Future<T>` |
| `async fn` + `await` | State machine (spec) | `AsyncFuture<T>` |

Reusing `Future<T>` keeps the awaiter side identical.

## Compiler changes — lexer/parser

Recognise `@gpu` as a function-level annotation. The annotation system doesn't exist yet — this is the **first user**. Adding a generic annotation slot to AST function declarations benefits future `@inline` / `@cold` / `@test` annotations as well.

## See also

- [`kernel-restrictions.md`](kernel-restrictions.md)
- [`runtime-abi.md`](runtime-abi.md)
- [`phases.md`](phases.md)

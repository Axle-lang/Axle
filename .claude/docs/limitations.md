# Axle — Known limitations & deliberate non-goals

This file catalogues things the compiler currently treats as
"works as designed" or "not yet supported" — behaviours a careful
reader of the code, or a user porting from C++/Rust/Java, might
expect to find but won't.

Each entry has a stable identifier so other docs can point at it
instead of re-explaining the same caveat. New entries land here
when a code review classifies the shape as informational ("not a
bug") rather than actionable.

The active workplan for *closing* these gaps lives in
[`.claude/roadmap/remaining.md`](../roadmap/remaining.md).

---

## 1. Major language features still gated

These are the things users will hit first. They are tracked at
top-priority on the roadmap, but as of today calling these
patterns produces a sema or codegen rejection.

| ID | Feature | Status |
|---|---|---|
| **G01** | **Generics monomorphisation** | Parser accepts `class List<T>` and `fn max<T>(…)`. Sema records `AxleType::Named.generic_args`. Codegen does not yet re-lower per-instantiation, so anything beyond the stdlib's hand-coded `ArrayList<T>` / `HashMap<K,V>` shapes won't compile. |
| **G02** | **Lambdas / closures** | No first-class function expressions. `Lambda` and `Import` `HirCallTarget` variants lower to `Unsupported` in codegen (see L11 below). Stream API, `forEach(consumer)`, `Optional.map` are blocked on this. |
| **G03** | **`async fn` / `async { … }` state machines** | Parser + sema accept the syntax. Codegen does not yet build the coroutine state machine — `async_block` always types as `AsyncFuture<Unit>` (see L04). The `Future` runtime ABI exists, the lowering does not. |
| **G04** | **Subtype dispatch on `catch`** | Codegen compares thrown class ids exactly. `catch (Exception e)` only catches values whose static type IS `Exception`, not subclasses. Fix is queued behind RTTI / itanium-style landing pads (Priority 1 on roadmap). |
| **G05** | **Class-static methods (`static fn`)** | Parser does not yet accept `static fn` inside class bodies. `Math.abs(x)` / `System.now()` ship as free functions in the stdlib prelude as a workaround. |
| **G06** | **Cross-file visibility / `pub` modifier** | Cross-file declarations are file-private today. The legacy `import { X } from "…"` syntax was removed when the stdlib bitcode/metadata pipeline landed. A future module-visibility design will reintroduce explicit exports. |
| **G07** | **Field inheritance on subclasses** | `class IOException extends Exception { }` does NOT inherit `code` / `message` — class layout doesn't yet embed base-class fields. The marker exception subclasses in `std/lang` are kept empty because of this. |
| **G08** | **Garbage collector** | Axle is not a GC language. Memory ships through ownership keywords (`@arena`, `@shared`, `@stack`, `@heap`) + escape analysis (see `09-MEMORY.md`). `System.gc()` is a no-op stub. |
| **G09** | **Per-target SIMD capability detection** | `@vectorize(width: N)` (E0292) checks against the *host* SIMD capabilities even when `--target` selects a cross-compilation triple. Cross-target SIMD lands when the explicit-target path needs it. |

---

## 2. Known asymmetries

### A01 — `function_builder::build` hardcodes `OwnershipKind::Borrowed` on `self`

The implicit `self` parameter that `with_self` injects is always
typed `Borrowed`. A logical destructor wants `Owned` (consume) but
`function::convert_destructor` doesn't go through `with_self` — it
emits a body-only function with a `Unit` return — so no current
caller observes the mismatch. `KindTemplate` has `Free` / `Method` /
`Constructor` but no `Destructor` variant, mirroring the fact that
destructors don't go through the `self`-binding path.

Re-open if a future change starts threading destructors through
`with_self`, or if a method's `self` ownership becomes a
user-visible knob.

---

## 3. Silent limitations (TODO comments, not diagnostics)

These are documented `TODO` / `MVP` / `limitation` comments that
don't currently surface as user-visible diagnostics. Tracked here
so the silence is explicit; transforming them into proper
diagnostics is on the roadmap.

| ID | Symptom | File |
|---|---|---|
| L03 | `lambda::check` ignores hits on generic params — tied to G01 (Generics) | `expr/lambda.rs` |
| L04 | `async_block` always typed `AsyncFuture<Unit>` — tied to G03 (async lowering) | `expr/async_block.rs` |
| L05 | AST `Pointer(T)` always lowers to `HeapOwned<T>` — Pointer semantics question, not a bug | `types/mod.rs` |
| L10 | Spawn methods on stdlib handle classes are rejected — tied to async/concurrency follow-ups | `concurrency/spawn.rs` |
| L11 | `Lambda` / `Import` HirCallTarget → `Unsupported` in codegen — tied to G02 (lambdas) | `calls.rs` |
| L15 | `pointer_wrapper_compatible` accepts `T ↔ HeapOwned<T>` — assignability design question | `assignability.rs` |

Six grey-zones remaining, all gated on broader features (G01–G03)
or on a design decision (Pointer / pointer-wrapper assignability).
Nine earlier entries (L01, L02, L06–L09, L13, L16, L17) shipped
and were retired — `git log --grep="(L0[0-9])"` for the commits.

---

## 4. Stdlib gaps

The current stdlib (see [`08-STDLIB.md`](08-STDLIB.md) §3) is
missing several classes that users coming from Java/TS will
expect. The redesign tracks the full list; the user-visible
ones :

- No `String` class methods. `s.length()` / `s.split(…)` /
  `s.trim()` don't exist — `string` is a primitive.
- No `Math`, no `Random`, no `Date` / `Instant` / `Duration`.
- No `Optional<T>` / `Result<T, E>`.
- No `Scanner`, no `StringBuilder`, no `Path`.
- Many `ArrayList` / `HashMap` methods still `throw
  UnsupportedOperationException` because the `#[axle_native]`
  bridge between the `.axle` declarations and the existing Rust
  impls is not yet wired.
- Constructors are partly missing — today's stdlib still uses
  factory functions (`fileNew(path)`, `bufferedReaderNew(stream)`,
  `atomicIntegerNew(n)`). The redesign moves everything to
  `new File(…)` etc.

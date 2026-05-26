# Exception dispatch

Axle's `throw` / `catch` uses a **polling MVP** — not the strict
LLVM exception-handling model (`invoke` / `landingpad` /
`resume`). This page describes what the compiler emits and how
catches dispatch.

## Why polling

Strict LLVM-EH requires `invoke` / `landingpad` / `resume` plus
MSVC SEH funclets on Windows. Polling is simpler and **Windows
MSVC-compatible out of the box** — no SEH funclets needed. The
move to strict LLVM-EH is on the contributor roadmap.

## How a throw flows

```axle
throw new IOException("disk full");
```

The compiler lowers the throw into two shapes depending on
context :

- **Inside a try-scope.** Write `(value_ptr, class_id)` into the
  active try-scope's value and class slots, branch to its
  dispatch block.
- **Outside any try-scope.** Call the runtime throw entry point
  (`__axle_throw(value_ptr, class_id)`), which stashes the
  thrown payload in a thread-local slot and returns to the
  caller. From the caller's side, the post-call poll picks it
  up.

## Post-call poll

After every call to a function whose declared `throws` set is
non-empty, the emitted IR includes a poll :

```llvm
%has_exc = call i1 @axle_has_exception()
br i1 %has_exc, label %dispatch.exc, label %normal.continue
```

If `has_exc` is true, control jumps to the local dispatch block
(or re-throws by falling through to the function exit). Calls to
fns proven non-throwing skip the poll entirely — zero hot-path
cost for the common case.

`axle_has_exception` is stamped with LLVM's `memory(read)`
attribute, so the optimiser knows the poll has no side effects
and can hoist invariant follow-on loads above it. The poll itself
costs one load + one branch on the hot path (predicted false
forever when nothing throws), so the polling overhead in a tight
non-throwing loop is two cycles per call.

## Catch dispatch

`try { stmts } catch (X e) { handler } catch (Y e) { handler }`
lowers to a value slot, a class slot, and a chain of `i32`
compares :

```text
try.body:
  <stmts>
  br label %try.exit

try.dispatch:
  %cls = load i32, ptr %class_slot
  %eq0 = icmp eq i32 %cls, <expected_id_0>
  br i1 %eq0, label %catch.0, label %try.dispatch.next.0

try.dispatch.next.0:
  %eq1 = icmp eq i32 %cls, <expected_id_1>
  br i1 %eq1, label %catch.1, label %try.rethrow
```

The expected class ids for each catch arm come from a
precomputed **subclass-closure table** — the transitive
`extends` set of every class, built once after type resolution.
`catch (Exception e)` therefore matches `Exception` plus every
subclass, with the dispatch chain expanded once per class id.

The closure is computed once after the type table is finalised
(`O(N²)` over the class count, single walk), so per-catch
dispatch is one `O(1)` table lookup at compile time and a chain
of compares at run time.

## Runtime ABI symbols

Every symbol name below is a stable runtime ABI constant — the
compiler never types them as inline string literals.

| Symbol | Role |
|---|---|
| `__axle_throw` | `(value_ptr, class_id)` — stashes the payload in the thread-local exception slot and returns. Setjmp/longjmp-backed today (polling MVP). |
| `axle_native_throw` | `(class_name_ptr, message_ptr)` shape — called from Rust-side native code. The runtime resolves `class_name → class_id` and hands off to `__axle_throw`. |
| `axle_has_exception` | `i1` poll, emitted after every call inside a may-throw function. |
| `axle_take_exception` | Consume the thread-local exception slot ; returns the `ptr` payload. |
| `axle_register_exception_class` | Emitted at `main`'s prologue for every user-visible exception class. |

There is no `axle_is_subclass` or `axle_get_exception_class_id`
runtime helper. Every class id is known at compile time and
stamped into the IR directly ; the dispatch chain is a plain
`i32 == expected_id` compare.

## See also

- [Reading compiler errors](../language/errors.md) — the user
  side of compile-time exception checking.
- [Recipes → Error handling](../recipes/error-handling.md) — the
  patterns Axle programmers actually write.
- [Under the hood overview](./README.md) — index of all
  internals pages.
- [Concept index](../concept-index.md) — every exception
  concept on one page.

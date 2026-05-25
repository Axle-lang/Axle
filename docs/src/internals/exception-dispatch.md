# Exception dispatch

Axle's `throw` / `catch` is a **polling MVP**, not strict LLVM
exception-handling. This page describes what the compiler emits.

## Why polling

Strict LLVM-EH requires `invoke` / `landingpad` / `resume`
instructions plus MSVC SEH funclets on Windows. The `inkwell`
crate currently doesn't expose `build_catch_pad` /
`build_catch_switch` / `build_cleanup_pad`. The polling model is
simpler and **Windows MSVC-compatible out of the box** (no SEH
funclets needed).

The move to strict LLVM-EH is tracked in the contributor-side
roadmap.

## How a throw flows

```axle
throw new IOException("disk full");
```

Sema lowers the throw to `HirStmtKind::Throw(HirThrowStmt { value, thrown_class })`
where `thrown_class` is the resolved class id (peeled through the
ownership wrappers). Codegen emits one of two shapes :

- **Inside a try-scope.** Write `(value_ptr, class_id)` into the
  active try-scope's value and class slots, branch to its
  dispatch BB.
- **Outside any try-scope.** Call `axle_throw(value)` /
  `__axle_throw(value, class_id)` ; the runtime stashes the
  thrown payload in a thread-local slot and returns `undef` to
  the caller.

## Post-call poll

After every call to a function whose `may_throw` analysis flagged
it as throwing, codegen emits :

```llvm
%has_exc = call i1 @axle_has_exception()
br i1 %has_exc, label %dispatch.exc, label %normal.continue
```

If `has_exc` is true, control jumps to the local dispatch BB (or
re-throws by falling through to the function exit). Calls to fns
proven non-throwing skip the poll entirely — zero hot-path cost
for the common case.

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

The expected class ids for each catch arm come from
`program.subclass_closure[&expected]` — a sema-stamped HashMap of
the transitive `extends` closure per class. `catch (Exception e)`
matches `Exception` plus every subclass, with the dispatch chain
expanded once per class id.

The closure is computed once after the type table is finalised
(O(N² classes), one walk), so per-catch dispatch is one O(1)
HashMap lookup.

## Runtime ABI symbols

All names live in `axle_common::abi::symbol` — codegen never
types them as string literals.

| Constant | Symbol | Role |
|---|---|---|
| `THROW` | `axle_throw` | Public throw entry point. The Rust-internal handler is `__axle_throw` (`THROW_INTERNAL`) ; the public façade calls into it. |
| `NATIVE_THROW` | `axle_native_throw` | `(class_name_ptr, message_ptr)` shape — called from `#[axle_native]` Rust code ; the runtime resolves `class_name → class_id` and hands off to `__axle_throw`. |
| `HAS_EXCEPTION` | `axle_has_exception` | `i1` poll, emitted after every call inside a may-throw function. |
| `TAKE_EXCEPTION` | `axle_take_exception` | Consume the thread-local exception slot ; returns the `ptr` payload. |
| `REGISTER_EXCEPTION_CLASS` | `axle_register_exception_class` | Emitted at `main`'s prologue for every user-visible exception class. |

There is no `axle_is_subclass` or `axle_get_exception_class_id`
runtime helper. The static class id is known to sema and stamped
into the IR directly ; the dispatch chain is a plain `i32 ==
expected_id` compare.

## See also

- [Reading compiler errors](../language/errors.md) — the user
  side of compile-time exception checking.
- [Recipes/error-handling](../recipes/error-handling.md) — the
  patterns Axle programmers actually write.

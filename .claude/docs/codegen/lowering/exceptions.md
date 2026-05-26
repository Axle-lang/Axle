# Exceptions lowering — polling MVP + throw/catch + class registration

`hir_codegen/exceptions/` — Axle's try/catch implementation is a
**polling MVP**, not strict LLVM-EH.

## Why polling

Strict LLVM-EH requires `invoke` / `landingpad` / `resume` + MSVC SEH
funclets. `inkwell` doesn't yet expose `build_catch_pad` /
`build_catch_switch` / `build_cleanup_pad`. The polling MVP is
simpler and **Windows MSVC-compatible out-of-the-box** (no SEH).

Tracking for the move to strict LLVM-EH:
[`.claude/roadmap/remaining.md`](../../../roadmap/remaining.md) §6.1.

## Runtime ABI symbols

All names live in `axle_common::abi::symbol` — codegen never types
them as string literals.

| Constant | Symbol | Role |
|---|---|---|
| `symbol::THROW` | `axle_throw` | Public throw entry point. The Rust-internal handler is `__axle_throw` (`symbol::THROW_INTERNAL`); the public façade calls into it. |
| `symbol::NATIVE_THROW` | `axle_native_throw` | Pure `(class_name_ptr, message_ptr)` shape — called from `#[axle_native]` Rust code; the runtime resolves `class_name → class_id` and hands off to `__axle_throw`. |
| `symbol::HAS_EXCEPTION` | `axle_has_exception` | `i1` poll, emitted after every call inside a may-throw function. |
| `symbol::TAKE_EXCEPTION` | `axle_take_exception` | Consume the thread-local exception slot; returns the `ptr` payload. |
| `symbol::REGISTER_EXCEPTION_CLASS` | `axle_register_exception_class` | `(class_name_ptr, class_id) → void` — emitted at `main`'s prologue for every user-visible exception class. |

There is **no** `axle_is_subclass` or `axle_get_exception_class_id`
runtime helper. The static class id of the thrown value is known to
sema and stamped on the throw stmt itself; the dispatch chain is a
plain `i32 == expected_id` compare (see below).

## HIR shape

`HirStmtKind::Throw(HirThrowStmt { value, thrown_class })` carries
both the operand and the resolved class id. Sema's
`stmt::exceptions::throw_stmt` peels the value's `HirType` through
`peel_class_id` at lowering time so codegen reads `throw.thrown_class.map(|t| t.0)`
without re-walking the type. `None` means a non-class throw — the
abort path doesn't need a class id, and the dispatch chain treats
the absence as "doesn't match any catch".

`program.subclass_closure: HashMap<TypeId, Vec<TypeId>>` (populated
by [`hir_analyses::subclass_closure`](../../sema/analyses/lowering-stamps.md))
caches the per-class transitive `extends` list ; the catch chain
reads `program.subclass_closure[&expected]` instead of recomputing
the closure per arm.

## The polling

### Throw

`throw new Foo(args)` builds the exception object, writes
`(value_ptr, class_id)` into the active try-scope's slots (when one
is on the stack) and branches to its dispatch BB. When no try-scope
is on the stack, the runtime path `axle_throw(value)` /
`__axle_throw(...)` aborts via the unhandled-exception handler.

### Post-call check

After each call to a fn whose `may_throw` is `true`, codegen emits:

```llvm
%has_exc = call i1 @axle_has_exception()
br i1 %has_exc, label %dispatch.exc, label %normal.continue
```

Sema's [`../../sema/analyses/effects.md`](../../sema/analyses/effects.md)
computes `may_throw`; codegen skips the poll for calls proven
non-throwing → zero cost for the normal hot path.

### Catch dispatch

`try { stmts } catch (X e) { handler }` lowers to a value-slot, a
class-slot, and a chain of `i32` compares. The expected class id of
each catch clause is resolved statically via
`HirType::peel_class_id` (the same predicate `thrown_class` is
stamped from), and the subclass closure cached on `HirProgram`
turns the per-class `extends` lookup into an O(1) HashMap hit:

```
try.body:
  <stmts>
  br label %try.exit

try.dispatch:                        ; reached via in-scope throw or post-call poll
  %cls = load i32, ptr %class_slot
  %eq0 = icmp eq i32 %cls, <expected_id_0>
  br i1 %eq0, label %catch.0, label %try.dispatch.next.0

try.dispatch.next.0:
  %eq1 = icmp eq i32 %cls, <expected_id_1>
  br i1 %eq1, label %catch.1, label %try.rethrow

catch.0:
  %e = load ptr, ptr %value_slot
  <handler 0>
  br label %try.exit

catch.1:
  %e = load ptr, ptr %value_slot
  <handler 1>
  br label %try.exit

try.rethrow:                         ; no catch matched
  ; reload value + class, propagate to outer try-scope or
  ; tail-call axle_throw / __axle_throw if none.
```

The MVP only matches **direct** throws inside the try body (and
post-call polling unwind paths). True dynamic-dispatch / class-
hierarchy matching is queued — it currently requires the thrown
class id to be statically known at the throw site, so a sub-class
caught at `catch (Exception e)` does not match unless the static type
of the throw was `Exception` itself.

## Class registration

At `main`'s prologue, codegen emits for each user-visible exception
class:

```llvm
call void @axle_register_exception_class(class_name_ptr, class_id)
```

The runtime registry (`axle_runtime::exception::EXCEPTION_REGISTRY`)
maps `class_name → class_id` so `axle_native_throw` can resolve the
class id from the Rust side.

## See also

- [`../../sema/analyses/effects.md`](../../sema/analyses/effects.md) — `may_throw` analysis
- [`../../sema/checks/exception-and-return.md`](../../sema/checks/exception-and-return.md) — E0005 checked propagation
- [`../runtime-interface/runtime-calls.md`](../runtime-interface/runtime-calls.md) — RuntimeCall builder
- `crates/axle_runtime/README.md` — exception registry detail

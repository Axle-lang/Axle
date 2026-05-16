# Exceptions lowering — polling MVP + throw/catch + class registration

`hir_codegen/exceptions/` — Axle's try/catch implementation is a **polling MVP**, not strict LLVM-EH.

## Why polling

Strict LLVM-EH requires `invoke` / `landingpad` / `resume` + MSVC SEH funclets. `inkwell` doesn't yet expose `build_catch_pad` / `build_catch_switch` / `build_cleanup_pad`. The polling MVP is simpler and **Windows MSVC-compatible out-of-the-box** (no SEH).

Tracking for the move to strict LLVM-EH: [`.claude/roadmap/remaining.md`](../../../roadmap/remaining.md) §6.1.

## The polling

### Throw
`throw new Foo(args)` emits:
```llvm
%exc = call ptr @axle_native_throw(class_id, message_ptr)
ret <whatever>
```

`axle_native_throw` stashes the exception in a thread-local slot and terminates the current fn (via `ret`).

### Post-call check
After each call to a fn whose `may_throw` is `true`, codegen emits:
```llvm
%has_exc = call i1 @axle_has_exception()
br i1 %has_exc, label %dispatch.exc, label %normal.continue
```

Sema's [`../../sema/analyses/effects.md`](../../sema/analyses/effects.md) computes `may_throw`; codegen skips the poll for calls proven non-throwing → zero cost for the normal hot path.

### Catch dispatch
`try { stmts } catch (X e) { handler }` emits:
```
try.body:
  <stmts>
  br label %try.exit

dispatch.exc:                   ; jumped from post-call check
  %class_id = call i32 @axle_get_exception_class_id()
  %matches = call i1 @axle_is_subclass(class_id, target_class_id)
  br i1 %matches, label %catch.X, label %dispatch.parent

catch.X:
  %e = call ptr @axle_take_exception()
  <handler>
  br label %try.exit

dispatch.parent:                ; not matched — propagates to enclosing try or unhandled
  ...
```

## Class registration

At `main`'s prologue, codegen emits for each user-visible exception class:
```llvm
call void @axle_register_exception_class(class_name_ptr, class_id)
```

The runtime registry (`axle_runtime::exception::EXCEPTION_REGISTRY`) maps `class_name → class_id` so `axle_native_throw` can resolve the class id from the Rust side.

## See also

- [`../../sema/analyses/effects.md`](../../sema/analyses/effects.md) — `may_throw` analysis
- [`../../sema/checks/exception-and-return.md`](../../sema/checks/exception-and-return.md) — E0005 checked propagation
- [`../runtime-interface/runtime-calls.md`](../runtime-interface/runtime-calls.md) — RuntimeCall builder
- `crates/axle_runtime/README.md` — exception registry detail (step 2)

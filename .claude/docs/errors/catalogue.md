# Error catalogue — E0xxx

Master index of error codes. Source of truth: `axle_sema::error::code::ErrorCode` and `axle_codegen::error::CodegenError`.

Codes are grouped by family (the leading `E0xxx` digit pair has no semantic meaning beyond grouping). Slots tagged "retired" remain reserved — see §"Implementation — adding a code" at the foot of this file for the allocation procedure.

## Type & shape (E0001-E0021)

| Code | Trigger |
|---|---|
| E0001 | Generic type / shape mismatch — used by 25+ named factories (`type_mismatch`, `var_decl_type_mismatch`, `argument_type_mismatch`, `invalid_cast`, non-bool condition, the enum diagnostics below, …) |
| E0002 | Undefined variable |
| E0003 | Duplicate declaration |
| E0004 | Cannot assign to immutable / access violation / `readonly` field write outside the constructor |
| E0005 | Unhandled / undeclared exception |
| E0006 | Wrong number of arguments |
| E0008 | `break` outside a loop |
| E0009 | Missing return value (bare `return;` in a non-void function) |
| E0010 | Read of a local uninitialised on every path reaching the read (definite assignment) |
| E0013 | `continue` outside a loop |
| E0014 | Undefined type |
| E0015 | Method not found on type |
| E0016 | Field not found on type |
| E0017 | Undefined namespace |
| E0018 | Callee expression is not callable |
| E0019 | Division / modulo by a **literal-zero** divisor — integer `0` **and** float `0.0`, both caught at compile time. A float `_ / 0.0` is a compile error, not an IEEE ±Inf/NaN producer: codegen's float-div guard traps a runtime float-zero divisor, so the literal case is rejected for consistency with that trap. A non-literal zero divisor is not analysed statically; it traps at runtime through the same codegen guard (integer and float alike). `division_by_zero` in `error::msg::arith`. |
| E0021 | Unreachable code after a terminator |

**Retired in this range** : E0007, E0011, E0012 (constructor helpers no pass calls) and E0020 (an unminted gap, kept for symmetry with the E0021 unreachable diagnostic). E0010 is active — the definite-assignment rule (read of a possibly-uninitialised local).

Two more shape gates in this family carry the generic **E0001** code rather than a dedicated slot:

- **Division / modulo overflow** — a literal `INT_MIN / -1` (or `% -1`) for the promoted target type: the mathematical quotient (`INT_MAX + 1`) does not fit and LLVM `sdiv` / `srem` produce a poison value, so `division_overflow` (`error::msg::arith`) rejects it at sema.
- **Void-operand arithmetic** — a `void`-typed operand (typically a call to a no-return-type function) used in an arithmetic expression is reported non-numeric through `arithmetic_non_numeric`, mirroring the cast path's void-operand rejection (`cast_void_operand` / `cast_void_call_operand`).

## Abstract classes & methods (E0022-E0025) — **retired**

The `abstract` keyword was removed: with no virtual dispatch it only ever
expressed a compile-time obligation, which a `trait` (RTTI-backed
dispatch) covers strictly better. E0022-E0025 are retired and their slots
remain reserved. Required-method contracts now go through traits
(E0026/E0029/E0030); a base class with a default body that subclasses
override is a plain `class`.

## Trait conformance (E0026, E0029-E0030)

Enforced by `hir_checks::trait_conformance` (the trait contract lowers to the shared `HirTypeDef::Trait` representation) — a class that names a trait in its `:` clause must satisfy the whole contract, and a trait-typed receiver only sees the contract.

| Code | Trigger |
|---|---|
| E0026 | A class declares `: T` but is missing one of `T`'s methods |
| E0029 | A class method's signature does not match the trait contract (parameter / return types differ) |
| E0030 | A method called through a trait-typed receiver is not in the trait's contract |

## Cross-crate resolution (E0028, E0035, E0036)

Raised by name resolution (`error::msg::name`) when a `use <dep>::…` path reaches into a declared dependency.

| Code | Trigger |
|---|---|
| E0036 | The named item does not exist in the referenced dependency |
| E0028 | The item exists in the dependency but is not `pub` |
| E0035 | The item is a `pub` top-level global (`const` / type-first variable) — `CrateExports` carries only functions and types, so a public global has no cross-crate export slot; named at the declaration site instead of surfacing the misleading "no such item" (E0036) |

## Shared allocation & construction (E0031, E0034)

| Code | Trigger |
|---|---|
| E0031 | `new shared T(…)` where `T` is a stdlib handle class (an `i64` registry handle, not a heap struct) — a refcounted `Shared<…>` header can't carry the handle, so methods read back a stale copy and abort cross-thread. Rejected in the `new` lowering (`expr::mem::allocation`); `Shared<UserClass>` stays valid. |
| E0034 | A plain `new T(…)` (an owned allocation with no `{strong, weak}` refcount header, typed `HeapOwned<T>`) is **assigned or returned into a `Shared<T>` slot**. The pointer-peeling assignability rules would otherwise wave the promotion through — a function's signature return type keeps a redundant owning layer (`Shared<T*>` = `HeapShared<HeapOwned<..>>`), so `return new T(…)` matches the `T → Shared<T>` widening arm — and at runtime the shared inc/dec/free would read the counts off unrelated memory and corrupt the heap (a segfault, not a diagnostic). Detected by `assignability::plain_new_into_shared` (a `HirExprKind::HeapAlloc` value into a `HeapShared` target) and rejected at the two construction sites: the return check (`hir_checks::return_type`) and the `let`-binding check (`hir_builder::stmt::var_decl`). Hint: construct it shared (`new shared T(…)`) or share an existing value (`Shared::wrap(…)`). The valid forms — `new shared T(…)` (`SharedAlloc`), `Shared::wrap(x)` (a `Call`), and aliasing / returning an existing `Shared<T>` (a `HeapShared` value) — are never `HeapAlloc`, so none is caught. |

## Member access & class construction (E0027, E0519, E0740, E0741)

Raised in `error::msg::oop` / `error::msg::access` / `error::msg::flow` when a class member is reached the wrong way or a class is constructed like a struct.

| Code | Trigger |
|---|---|
| E0027 | A static (class / utility) member is reached with `.` instead of `::` (`Foo.staticMethod()`) — `.` is the instance-member operator, statics use the `::` path. Hint rewrites it to `receiver::method(...)`. |
| E0519 | A call to a private (`__`-prefixed) method from **outside** its defining class (a different class, or a free function). A `__` method is an internal helper that may break the class's invariants (`map.__rehashInto(0)` sets `cap = 0`), so it is same-class-only. This makes every call site of a `__` method enumerable, the soundness precondition the [relational bounds engine](../sema/analyses/relational.md)'s interprocedural `cap >= 1` discharge relies on. Raised in `hir_builder/expr/dispatch/calls/method.rs` `check_private_method_access`. |
| E0740 | A constructor may leave a non-nullable heap field unassigned on a path that completes construction — the field is zero-initialised to null and its teardown dereferences that null. Checked by `hir_checks/ctor_field_init.rs`, which asks `hir_checks::zero_init_owner` the question that actually matters: does leaving *this* field at zero hand the rest of the compiler a live pointer that is not there? An `i32` starting at 0 is harmless and a `Nullable<T>` starting null is what the language says; the diagnostic fires only where the zero word is read back as a pointer — the synthesised destructor frees it, an access dereferences it. Hint: assign the field on every branch, or declare it `T | null`. |
| E0741 | `ClassName { field: … }` brace-initialisation applied to a `class` / `exception` — a class carries a runtime type tag and (for a subclass) an inherited layout that brace-init cannot populate. Hint: build it with `new ClassName(...)`; brace-init is only for plain `struct` value types. |

## Inheritance graph (E0001 subclasses-Exception, E0032 cycle, E0033 multiple bases)

Enforced by `hir_builder::passes::check_inheritance`, which runs once every
class id is registered (after `preregister_field_layouts`) so it sees the
**complete** base chain regardless of source declaration order.

| Code | Trigger |
|---|---|
| E0001 | A user `class` subclasses `Exception` (or transitively reaches it) — declare an exception type with `exception X { … }` instead. Order-independent: `class A : B` / `class B : Exception` is rejected whichever is declared first. The `exception`-form (`is_exception`) and stdlib modules are exempt. |
| E0032 | An inheritance cycle — a class's base chain reaches itself (`class A : B` / `class B : A`, or `class A : A`). Each class that is genuinely part of the cycle is reported; a class merely descending into a cycle is not, so the error count is the cycle size, not multiplied by its tails. |
| E0033 | More than one **base class** in a `:` supertype list — `class C : A, B` where both `A` and `B` are classes. Axle is single-inheritance; the `:` list may name at most one base class (plus any number of traits). Sema classifies each supertype via the `name → DeclarationKind` registry and rejects a second class. |

## Enums (E0001 factories)

Enum declaration, construction and pattern diagnostics share the generic
`E0001` code (named `SemanticError` factories in `error::msg::flow`). They
fire in `hir_builder::type_def::enum_` (declaration), the variant-ctor
lowering (`expr::dispatch::calls::free_function`), and pattern lowering /
exhaustiveness (`expr::ctrl::match_expr`).

| Factory | Trigger |
|---|---|
| `enum_backing_not_integer` | `enum E : T` where `T` is not a signed integer |
| `enum_discriminant_not_const` | a `= …` discriminant that isn't a constant integer fold |
| `enum_discriminant_out_of_range` | a discriminant that doesn't fit the backing type |
| `duplicate_enum_discriminant` | two variants resolve to the same tag |
| `enum_payload_unsupported` | a payload field other than a scalar or `string` (owning objects / arrays) |
| `enum_ctor_arity` / `enum_ctor_arg_type` | wrong payload arg count / type at `E::V(…)` |
| `variant_pattern_on_non_enum` | an `E::V` pattern against a non-enum scrutinee |
| `unknown_enum_variant` | a variant name the enum doesn't declare |
| `variant_pattern_arity` | a variant pattern binding the wrong field count |
| `match_not_exhaustive_enum` | a `match` missing variants (names the gap) |

## Ownership declaration (E0281-E0283)

| Code | Trigger |
|---|---|
| E0281 | `mut<T>` parameter declared but never mutated |
| E0282 | *(retired, never minted)* refcount op on non-`Shared<T>` operand — the variant is reserved in `error/code.rs` but no factory raises it; `axle_diagnostics` aliases the legacy name onto E0503 |
| E0283 | mutation through a read-only `self` receiver — a field write, or a call to a `mut self` / `own self` method, in a method declared `self` (not `mut self`). Declare the method `mut self` to write the receiver. Raised by `hir_checks::ownership::receiver_mut`; constructors / destructors carry an implicitly mutable receiver and are exempt |

**Retired** : E0280 (`own<T>` consumed twice, counter-based) — superseded by the branch-aware flow walker E0501. The legacy name resolves through `axle_diagnostics::ErrorCode::legacy_name` so old snapshot tests and external references keep working.

## Bounds (E0293-E0294)

| Code | Trigger |
|---|---|
| E0293 | Index proven out of bounds (literal index or static range overflow) |
| E0294 | Index proven negative |

**Retired** : E0295 — sema's `range_check` accepts silently when the bound cannot be proven, so the diagnostic was never emitted. The slot is reservable for a future opt-in strict-mode bounds check.

## Ownership flow lattice (E0501-E0513)

| Code | Trigger |
|---|---|
| E0501 | `own<T>` consumed on more than one control-flow path (refines retired E0280 with branch-awareness). Also fires on a use after a **move into an owning collection**: a call argument bound to a parameter stamped `ContainerMove::Consumes` (a move-in owned `string` element of `HashMap.put` / `HashSet.add` / `ArrayList.add`, stamped by `instantiate::element_ownership::insert_reclaim_and_mark_moves`) marks the binding `Consumed`, so a later read reports through the same `use_after_consume` factory. A co-owned `Shared<U>` element is never consumed — the caller keeps its reference. |
| E0504 | `own<T>` argument transferred from a binding the caller only borrowed (a `Consumes`-stamped container parameter triggers the same borrow guard) |
| E0505 | Conditional consume — one branch consumed, another reached past it, a later read merges them into `MaybeConsumed` |
| E0506 | Use after free — read through a binding after `free(x)` dropped it |
| E0508 | Refcount imbalance — `__retain(x)` calls outnumber `__release(x)` (or vice versa) on a binding |
| E0511 | Local of a `Closeable`-implementing class went out of scope without a visible `close()` |
| E0513 | A reference-typed `borrowed`/`mut` binding escapes its owner — *returned* from the function, *stored into a field*, *stored into an array element*, or *stored through a pointer*. Second-class references: only `own`/`Shared<T>` may outlive the call. The receiver `self` is exempt (returning `self` for chaining is sound). See [`../sema/checks/borrow-escape.md`](../sema/checks/borrow-escape.md). |

**Reserved** : E0502, E0503, E0507 — lattice expansions gated on the loop-fixpoint refinement; defined in `axle_diagnostics::ErrorCode` but no factory mints them. E0512 — the variant exists in `error::code::ErrorCode` but no factory mints it: `malloc<T>(n)` over a refcount- or destructor-bearing element type compiles safely, because the cleanup pass emits the matching per-element walk through `HirStmtKind::FreeArray`, so no diagnostic is needed.

## `own ↔ Shared<T>` transitions (E0520-E0522, reserved)

**Reserved — not minted.** No factory in `axle_sema::error::msg` allocates E0520, E0521, or E0522, and the `ErrorCode` enum has no such variants. `Shared::wrap(x)` and `Shared::try_unwrap(s)` are compiler-intrinsic dispatches (`hir_builder/expr/dispatch/calls/method.rs`): an arity error on either reports through **E0006**, and the borrow / consume state of the argument flows through the existing ownership-flow lattice (E0501 / E0504 / E0505) rather than a dedicated transition code. The E0520-E0522 range stays reserved for dedicated transition diagnostics if those flow cases ever need their own codes.

| Reserved slot | Intended trigger (not implemented) |
|---|---|
| E0520 | `Shared::try_unwrap(s)` on a `Shared<T>` whose uniqueness cannot be proven at the call site |
| E0521 | `Shared::wrap(x)` where `x` is borrowed — promoting a borrow into a refcounted owner |
| E0522 | `Shared::wrap(x)` where `x` was consumed earlier on this path — double-consume |

## Concurrency (E0509-E0510)

| Code | Trigger |
|---|---|
| E0509 | `spawn fn(&local, …)` — argument captures a caller-local address; the spawned thread can outlive the caller's frame |
| E0510 | Double `await` on the same `Future<T>` handle (each handle is a one-shot consumable) |

## Iteration (E0517-E0518)

| Code | Trigger |
|---|---|
| E0517 | `for … of <expr>` iterable is not a `Range<T>`; the iterator-protocol lowering for arbitrary iterables is not implemented |
| E0518 | `for … of` over a `Range<T>` whose element type `T` is not an integer (e.g. a floating-point range `0.0..2.0`); the induction steps by 1 in an integer register, so a non-integer range element has no valid lowering |

## Aliasing (E0526, reserved)

**Reserved — not minted.** The `ErrorCode` enum has no E0526 variant and no factory allocates it. The dynamic-array alias case is handled conservatively by the cleanup pass (`hir_passes::drop_insertion`), which deduplicates aliases and emits a single cleanup per underlying buffer rather than rejecting the program. The slot is reserved for a dedicated diagnostic if an unresolvable alias origin ever needs to be surfaced as an error.

## Unimplemented language features (E0700-E0708)

These are sema-side rejections with a precise span for shapes the parser accepts but codegen does not lower yet.

| Code | Trigger | Status |
|---|---|---|
| E0700 | A lambda that is `async`, references `self`, or is itself a nested capturing closure — the one shape still rejected outright. A non-async lambda otherwise lowers fully: non-capturing hoists to a plain `HirFunction` (`HirExprKind::FnValue`), and one capturing only by-value scalars / `Shared<T>` hoists to a closure (`HirExprKind::Closure` + `EnvCapture`) — see E0731/E0733/E0734 for the capture-shape rejections on that accepted path. | PARTIAL (async lambda unlowered) |
| E0701 | `async { … }` block at expression position (`spawn fn(...)` + `future.await()` are supported) | SPEC ONLY |
| E0703 | `try (resource) { … }` (try-with-resources) | SPEC ONLY |
| E0704 | Retired — was the `unset(x)` placeholder; `unset` is not a keyword. The slot is not reused | RETIRED |
| E0705 | Nested type declaration (nested `class` / `struct` / `trait` — only nested `fn` is lifted today) | SPEC ONLY |
| E0707 | Raw-pointer operation outside `unsafe` — dereference of a `ptr<T>` or an `i64 ↔ ptr<T>` cast performed outside an `unsafe { … }` block | ENFORCED |
| E0708 | `getUnchecked(arr, i)` / `setUnchecked(arr, i, v)` used outside an `unsafe { … }` block | ENFORCED |
| E0709 | A **trait-typed field** (`source : Trait`, incl. the `own` / `shared` spellings) whose trait has a genuine (non-box) **class implementer**. The field storage lowers to a plain object pointer, but the ownership qualifier is dropped in lowering (the parser collapses `own` / `shared` onto a `StructField.is_shared` bool sema never reads), so a class object stored in it would **leak** — an `own` field is never freed, a `shared` one never refcount-balanced. A **boxed value** field (a primitive / `struct` / `enum` coerced into the trait, §5.11.5) is memory-safe (conservatively leaked) and **compiles** — only the class case is rejected, before the silent resource leak ships. Raised by `hir_checks::trait_field_gate`, gated off the LSP / stdlib paths. Told apart from a box by `HirProgram::trait_box_rows` (`box_class`). Partitioned against **E0605** (a trait with no implementor at all in a value position). Hint: hold a concrete class type, or a `Shared<SomeClass>`. | ENFORCED |

E0707 and E0708 are not unimplemented-feature placeholders: they are the
active memory-safety gates that confine the unchecked-access surface to
`unsafe` blocks (so the danger stays grep-exhaustive). E0707 is raised
by `axle_sema`'s raw-op gates in `hir_builder::expr::coerce::type_ops`
(casts) and `hir_builder::expr::access_grp` (deref read / write). E0708
is raised by `hir_builder::expr::dispatch::calls::unchecked_index` — the
two reserved intrinsic names `getUnchecked` / `setUnchecked` are the
bounds-guard-skipping counterpart of Rust's `slice::get_unchecked`: each
lowers to an ordinary `HirExprKind::Index` read / `HirLValue::Index`
write stamped `BoundsCheckPolicy::Elided`, so codegen needs no new path
— it reads the field it already reads for a checked `arr[i]` (CONV-001).
The full mechanism — gated operations, the per-function `unsafe` scope,
and the adjacent array-cast rules — is consolidated in
[`../sema/checks/unsafe-gate.md`](../sema/checks/unsafe-gate.md).

## Lambda / closures (E0730-E0734)

Sema-time rejections on the Stage-1 capturing-closure surface — a
lambda whose captures are restricted to by-value scalars, and whose
environment must not outlive the frame that created it.

| Code | Trigger |
|---|---|
| E0730 | A lambda parameter's type cannot be inferred: it is untyped and the lambda is not in a position that supplies an expected function type (a call argument against a `(T, T) => …` slot, or a typed `let`). Distinct from E0700 / E0731. |
| E0731 | A lambda captures an owning / non-scalar value by value — Stage 1 captures only by-value scalars. Hint: pass it as a parameter. |
| E0732 | *(retired, never minted)* formerly rejected a lambda capturing a `Shared<T>` value; such a capture is now co-owned into the closure environment (its refcount balanced by escape / drop-insertion), so no diagnostic fires. The wire slot is kept stable. |
| E0733 | An assignment writes to a captured variable — captures are by value, so the write would not be visible outside the lambda. |
| E0734 | A capturing closure flows into `spawn` or is held live across `await` — its environment could outlive the creating frame. Raised by `hir_checks::closure_capture`, run after the double-await check (`checks_schedule.rs`). |

**Reserved / referenced but never minted** :
- **E0702** — slot kept open for the `HirCallTarget::Import` codegen-leak case; sema intentionally accepts unresolved imports as deferred. Codegen's `IMPORT_CALL_LEAKED_PAST_SEMA` marker mentions the code but no sema factory mints it.
- **E0706** — retired. It was reserved for `HirExprKind::Global` reaching codegen back when top-level globals were unlowered; codegen now materialises top-level constants directly (a constant initialiser is required — see E0720 below), so the leak marker is gone.

## Concurrency dispatch (E0710-E0713)

Sema-time rejections on `spawn` call shapes whose ABI codegen cannot lower into a spawn thunk.

| Code | Trigger |
|---|---|
| E0710 | `spawn fn(...)` argument ABI does not match the spawn thunk's unpack contract |
| E0711 | `spawn obj.method(...)` on a stdlib handle class — the receiver is an `i32` registry handle, not a pointer |
| E0712 | `spawn new HandleClass(...)` — constructor ABI on an `i32`-handle class doesn't match the spawn thunk |
| E0713 | `spawn target` where `target` is not `Free`, `Method`, or `new ClassName(...)` (constructor / builtin / lambda / import callees are not lowered) |

## Vectorize loop hint (E0292)

| Code | Trigger |
|---|---|
| E0292 | `@vectorize(width: N)` requests a lane width the target CPU cannot execute — `N` exceeds the host's (or `--target`'s) maximum lane count. Raised by `vectorize_width_unsupported` in `error::msg::simd`; the hint suggests dropping the width, lowering it, or passing a `--target` whose feature set covers it. |

## SIMD vector method dispatch (E0714-E0718, E0727)

Sema-time rejections at the surface call site for vector builtins. See [`../simd/builtins.md`](../simd/builtins.md) §"Errors" for the per-shape detail.

| Code | Trigger |
|---|---|
| E0714 | Unknown method on a vector type (`f32x8.frobnicate()`), or the type-name spelling of an instance op (`f32x8.sum(v)` — call it on the value, `v.sum()`) |
| E0715 | Wrong number of arguments for a SIMD vector builtin (`a.fma(b)` — `fma` takes two operands) |
| E0716 | Argument type doesn't match the SIMD builtin's expected signature (`a.fma(b, 7)`), or a lane index (`v[k]` / `v.lane(k)` / `v.withLane(k, x)`) is outside `[0, lanes)` or non-const, or a shuffle index array entry (`v.shuffle([...])`) is outside `[0, 2·lanes)` |
| E0717 | Literal-list constructor lane count mismatch (`f32x8(1.0, 2.0)`) |
| E0718 | Lane-kind op on the wrong lane family — a float-only op (`fma`) on integer lanes, or an integer-only op (`movemask`) on float lanes; promotes the codegen-side lane-type invariant to a sema-time diagnostic |
| E0727 | `v.movemask()` on a shape with more than 32 lanes (`i8x64`) — one bit per lane cannot pack into the result `i32` |

## Concurrency verbs (E0719, E0728, E0729)

| Code | Trigger |
|---|---|
| E0719 | Wrong consumption verb across the two concurrency worlds: `await` on a `Task<T>` (a thread is **joined** — hint points at `.join()`) or `.join()` on a `Future<T>` (an async machine is **awaited**). |
| E0728 | `await` on a non-`Future` operand — `await` peels `Future<T>` only, so awaiting an already-resolved value (e.g. the result of `fut.timeout(ms)`) or any non-awaitable would resume a coroutine over a value with no future handle. Both E0719 and E0728 are minted by `error::msg::concurrency`. |
| E0729 | `spawn` / `await` of a value whose result type cannot ride the uniform `i64` task/future handle ABI. The spawn thunk widens the result to an `i64` and `await` narrows it back, so only integer / float scalars, heap / borrow / arena pointers, strings, stdlib handles, and boxable composites (tuple / user struct / fixed-size array) round-trip; a raw `ptr`, SIMD vector, function value, range, nullable, or nested `Task` / `Future` has no defined transport. Gated in `hir_checks::async_check` so codegen's `thunk::widen_value_to_i64` / `await_op::narrow_i64_to_hir_type` never reject the type with an internal error (CONV-001). Hint: box the value behind a heap pointer and spawn / await that. |

## Top-level constants (E0720)

| Code | Trigger |
|---|---|
| E0720 | A top-level global (`const` / `let`) has no initialiser, or its initialiser is not a constant expression (a literal, optionally negated). A type clash between the annotation and the constant is **E0001**. |

## Async structural gates (E0721-E0723, E0725-E0726)

`hir_checks/async_check` — the shapes the flat coroutine state
machine cannot express, rejected before the `async_lowering`
transform rewrites the body. Each of these fires **only inside an
`async fn` body** (`AsyncRules` is built with
`in_async_body: f.is_async`): the same `await`-in-a-loop shape is legal
in an ordinary function. See
[`../sema/transforms/async-lowering.md`](../sema/transforms/async-lowering.md).

| Code | Trigger |
|---|---|
| E0721 | `await` (or `.timeout(ms)`) inside a `while` / `do-while` / `for` / `for-of` loop in an `async fn` body — the loop+dispatch machine cannot re-enter a structured loop |
| E0722 | `await` (or `.timeout(ms)`) inside `defer` / `synchronized` / a `try` carrying a `finally` / try-with-resources in an `async fn` body — the per-invocation cleanup scopes would fire at every suspension. A bare `try`/`catch` is allowed. |
| E0723 | `async fn main` — the entry point cannot be a lazily-pumped coroutine |
| E0725 | Arena allocation in an `async fn` body — the arena resets at every exit and a suspension is an exit |
| E0726 | `async fn` without a suspension point (`await` / `.join()` / `.timeout`) — a one-state machine is a plain function paying coroutine overhead |

**E0724 is retired.** The slot stays allocated in
`error::code::ErrorCode` (wire stability), but nothing emits it:
`spawn` of an `async fn` is supported — the worker thread drives that
coroutine on its own thread-local task table and reactor, and the spawn
thunk emits `axle_coro_create` + `axle_coro_await`. `async_check`'s own
`test_async_check_spawn_async_fn_is_allowed` asserts the code does not
fire; the runtime contract is
`tests/samples/compile_pass/concurrency/spawn_async_worker.axle`.

## Array spread & concat (E0735-E0737)

Raised in `error::msg::types` at the spread / `+` / `.concat` lowering site.

| Code | Trigger |
|---|---|
| E0735 | A `...` spread appears outside an array literal `[ … ]` — spread is only meaningful when splicing into an array literal. Hint: wrap it (`[ ...arr ]`) or drop the `...`. |
| E0736 | A spread / `+` / `.concat` operand is not an array `T[]` — these apply only to arrays. |
| E0737 | An array spread / concat copies a `T[]` whose elements own a resource (destructor / owned heap field) — a copy would create two owners and double-free at scope exit. Hint: wrap the elements in `Shared<…>` so a copy co-owns the referent. |

## Join — `Async::all` / `await all` (E0738-E0739)

`hir_builder::expr::dispatch::calls::async_call` — the storable-join mint
(`HirExprKind::JoinCreate`). See
[`../concurrency/join-all.md`](../concurrency/join-all.md).

| Code | Trigger |
|---|---|
| E0738 | `Async::all(x)` / `await all x` where `x` is not a `Future<T>[]` — not an array at all, or an array whose element type isn't `Future<T>`. |
| E0739 | `Async::all` called with the wrong number of arguments — it takes exactly one (the futures array). |

Reused: **E0729** (the joined element type `T` must be handle-portable — the
same predicate `spawn` / `await` gate on), **E0721/E0722** (an `await all`
suspension in a loop / protected scope, exactly like a bare `await`),
**E0510** (double-await on a stored `Future<T[]>` handle — the existing
linear-use walker already tracks any `Future<_>`-typed local/param
uniformly, so a joined handle is covered with no dedicated code).



Monomorphisation-time rejections at the instantiation / call site. E0601 is minted by `stdlib_class/instantiate/bounds.rs`; E0602 by `hir_builder/expr/ctrl/match_type.rs`; E0603 by `stdlib_class/instantiate/free_fn.rs` (at the call site); E0604 by `stdlib_class/instantiate/bounds.rs`; E0605 by `hir_checks/value_trait_use`; E0606 by `stdlib_class/instantiate/bounds.rs`; E0608 by `expr/dispatch/calls/free_function.rs`; E0609 by `hir_checks/trait_conformance`. See [`../sema/typing/traits-and-generics.md`](../sema/typing/traits-and-generics.md).

| Code | Trigger |
|---|---|
| E0601 | A trait bound `<T: Trait>` is not satisfied by the concrete type argument supplied at the call site (`save(socket)` where `Socket` is not `Serialize`). The diagnostic points at the argument, not the generic definition. Satisfaction is by any of three paths — `class_implements`, the trait's `impl Self` table, or structural conformance. |
| E0602 | A `match type` arm marked `unsupported "msg"` is selected — by a concrete scrutinee or at a generic instantiation. Raised in sema (carrying the author's message) so the residual node never reaches codegen. |
| E0603 | A generic free function call cannot infer a type parameter from its arguments — the parameter appears only in the return type (`fn make<T>() : T`) or in no inferable position. Hint: supply it explicitly with a turbofish call `make<Type>(…)`. |
| E0604 | A generic stdlib collection (`HashMap` / `ArrayList` / `HashSet`, carried-body forms) is instantiated with a **by-value owned / heap class** element — one declaring a destructor or owning a heap field (`owned_element_in_carried_collection` in `stdlib_class/instantiate/bounds.rs`). Such an element has no per-element store-inc, so the instance would leak it. `Shared<U>` and `string` elements are **not** gated: the per-instance `instantiate::element_ownership` pass balances the co-owned `Shared<U>` stores and the synthesised destructor frees the stamped owned `string` slots (see [`../memory/runtime/destructors.md`](../memory/runtime/destructors.md) §"Generic stdlib collections"). Hint: use a value or primitive element type. |
| E0605 | A trait with no implementing class at all (neither a primitive `impl Self` nor a box) is used as a value / parameter / field type. Its set of vtable rows is empty, so a value typed as that trait has nowhere to dispatch — the guard rejects it here rather than letting codegen ICE on the empty `trait_dispatch_rows`. Hint: add a class that satisfies the trait, or an `impl Self`. |
| E0606 | A class satisfies a trait bound `<T: Trait>` structurally (it provides the required methods) but **omits a method the trait supplies a default for**, without declaring `: Trait`. A default body is grafted only for an explicit implementor, so the structural class would carry no vtable row for that slot and a bounded call would abort at runtime. Rejected here. Hint: declare `: Trait` on the class to inherit the default. |
| E0608 | A non-generic free function is called with explicit type arguments (`f<i32>()` where `f` declares no type parameters). The turbofish form only binds against a generic function's type parameters, so the arguments have nothing to bind. Hint: remove the `<…>`. |
| E0609 | An `exception` declares a trait supertype. A throwable carries its `__type_id` RTTI tag in a *trailing* slot (the fixed `ExceptionPayload` ABI), whereas trait dispatch reads the tag from the *leading* header slot — so the combination would read the first user field as the tag and miscompile. Rejected in sema (and re-asserted at codegen by the trait-dispatch invariant, which reads the tag from offset 0). |

**Reserved in this range** : E0604, E0605, E0606 and E0608 are now minted (see the table above); only E0607 stays open for the generics / traits family. The reserved slot carries **no `ErrorCode` variant** (`axle_sema::error::code` has only the reserved comment). Some trait-correctness cases are already covered by existing codes, so no new code is minted for them:

- A **static** class method offered against an **instance** trait contract is reported as a missing body — **E0026** (`trait_conformance::signature_matches` rejects a receiver-less method, since trait dispatch prepends a receiver with no parameter slot).
- A trait-method **override / inherited signature mismatch** is **E0029** — conformance re-checks the full base chain, so an override whose signature drifts from the contract is caught.
- A checked exception that escapes a **trait-typed call** is **E0005** — the call site enforces the trait method's declared `!` set exactly like a direct call.

E0607 is earmarked for a future non-dyn-compatible `dyn Trait` diagnostic (the `dyn` fat-pointer itself is resolved-by-design — see `roadmap/README.md`). A value typed as a trait with **zero implementing classes** — whose empty `trait_dispatch_rows` could ICE at codegen — is caught upstream by **E0605**.

## Internal invariants (E0001)

When a compiler stage observes state an earlier pass should have prepared, it surfaces a **compiler-bug** diagnostic through the normal channel (all under the generic **E0001** code) rather than aborting the process — so a tooling change that skips a pass shows up as a real error. These are *not* user-programming errors; each ends with "this is a compiler bug — please report it" (or, for the stdlib-metadata family, "rebuild the stdlib"). They live in `error::msg::internal`:

| Factory | Surfaced when |
|---|---|
| `pre_pass_missing` | a declaration a pre-registration pass should have registered is absent |
| `field_layouts_missing` / `cleanup_local_type_missing` | a type / local table fell out of sync with a later pass |
| `drop_insertion_scope_imbalance` / `pass_schedule_invalid` | per-block push/pop or pass-order discipline drifted |
| `stdlib_metadata_unknown_type` / `stdlib_metadata_missing` / `stdlib_metadata_id_drift` | the compiled `stdlib_meta.bin` is out of sync with the running compiler (id tables / injected metadata) |
| `stdlib_template_slot_name_collision` | two methods share a short name while remapping a generic stdlib template's method slots — internal `self.m(…)` calls would mis-dispatch |
| `instantiation_shape_invalid` / `generic_method_clone_failed` / `builtin_generic_wrapper_desync` | a generic-instantiation invariant broke |
| `inferred_leaked_into_hir` / `pointer_peel_failed` / `invalid_compound_operator` / `vector_literal_construct_as_method` | a residual node reached a stage that a prior pass should have resolved / rejected |

One genuinely user-facing shape gate also rides E0001 rather than a dedicated slot: **`or_pattern_binding`** (`error::msg::flow`) — a binding inside an or-pattern branch (`Some(x) | None`) leaves the local uninitialised on the non-matching branches, so it is rejected with a "split the binding into its own arm" hint.

## Codegen errors

Codegen does not allocate `Exxxx` slots. It emits typed `CodegenError` variants:

| Variant | Trigger |
|---|---|
| `LlvmError { message }` | `inkwell::BuilderError` or any LLVM-side failure wrapped at the call site |
| `EmitError { message }` | Module emission failure (`TargetMachine::write_to_file`, bitcode serialisation, …) |
| `Unsupported { feature }` | HIR variant accepted by sema but not yet lowered (the corresponding sema rejection is the `E07xx` family above) |
| `Internal { message }` | Invariant violation — sema bug that slipped through, or a contract breach between codegen helpers |
| `RuntimeLibNotFound { lib_name, searched }` | `libaxle_runtime.a` / `libaxle_stdlib.a` missing from the search path |

Message templates live in `axle_codegen::error::msg::*` (one submodule per topic: `layout`, `runtime`, `cast`, `builtin`, `exception`, `linker`, `invariants`, `gate_violations`). The `*_LEAKED_PAST_SEMA` markers in `invariants.rs` cover the codegen-side counterpart of each `E07xx` sema rejection — if a sema-clean compilation triggers one, sema regressed. `invariants.rs` also carries `ir_shape_violation`, the wrapper for an `axle_codegen_kernel` IR-assembly refusal (`IrError::Shape`) surfaced as `Internal`.

## Implementation — adding a code

1. Allocate the variant in `axle_sema::error::code::ErrorCode` (keep the slot's first-line comment so the catalogue can be regenerated mechanically).
2. Add the named factory in `crates/2-sema/axle_sema/src/error/msg/<topic>.rs` — never inline `format!` at the diagnostic site.
3. Wire the check in `crates/2-sema/axle_sema/src/hir_checks/` (or the matching `hir_analyses/` / `hir_passes/` that owns the rule).
4. Add a fixture in `tests/samples/compile_fail/`.
5. Update this catalogue.

## See also

- [`README.md`](README.md) — the 5 non-negotiable rules
- `crates/2-sema/axle_sema/src/error/code.rs` — the authoritative enum
- `crates/3-codegen/axle_codegen/src/error/msg/` — codegen message templates

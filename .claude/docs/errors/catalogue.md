# Error catalogue — E0xxx

Every diagnostic code, its condition, whether it is live, and where it is minted.

The enum in `crates/2-sema/axle_sema/src/error/code.rs` is the **authoritative**
list. This page is kept by hand against it: no tool writes it, so a new code is
added here in the same commit that mints it. The wire spelling is kept in lock-step
by `error_code_wire!`, whose `match` is exhaustive — adding a variant without
listing it there is a compile error, so the enum and the wire table cannot drift
apart.

```
ErrorCode variant ──▶ def_error! factory (error/msg/<topic>.rs) ──▶ check site
      │                        │                                        │
      │                        └─ no factory ─▶ reserved / retired      │
      └─ error_code_wire! ──▶ stable_id() "E0001" ──▶ LSP boundary      ▼
                                                              tests/samples/compile_fail/
```

## Status vocabulary

| Status | Meaning |
|---|---|
| **live** | a factory mints it; a user program can trigger it |
| **reserved** | no factory mints it — safe to claim for its stated purpose |
| **retired** | deliberately never minted again; the number stays allocated so no two compiler versions disagree on what it says |
| **not a slot** | no variant and no factory; the number was never allocated to a diagnostic and is free to claim |

A retired or reserved slot carries a variant only when something still names it
(a test, a sample); otherwise it is listed in the module header of `error/code.rs`
and keeps no variant.

## Codes by family

| Page | Covers |
|---|---|
| [`codes/types-and-members.md`](codes/types-and-members.md) | type & shape, trait conformance, cross-crate, import paths, construction, member access, inheritance, enums, top-level constants |
| [`codes/ownership-and-bounds.md`](codes/ownership-and-bounds.md) | ownership prefixes, index bounds, the flow lattice, `own` / `Shared<T>` transitions, iteration, aliasing |
| [`codes/concurrency.md`](codes/concurrency.md) | spawn dispatch, concurrency verbs, handle portability, async structural gates |
| [`codes/closures-and-arrays.md`](codes/closures-and-arrays.md) | lambda capture, array spread & concat, join |
| [`codes/simd.md`](codes/simd.md) | vector method dispatch, `@vectorize` width |
| [`codes/unimplemented.md`](codes/unimplemented.md) | parsed-but-unlowered surface, and the enforced unsafe gate |
| [`codes/internal-and-codegen.md`](codes/internal-and-codegen.md) | compiler-bug invariants and `CodegenError` |

## Every code

| Code | Condition | Status | Minted by |
|---|---|---|---|
| `E0001` | Type mismatch | live | `error/msg/*.rs` (types, arith, flow, internal and other topic files) |
| `E0002` | Undefined variable | live | `error/msg/name.rs`, `hir_builder/expr/leaves/identifier.rs` +1 |
| `E0003` | Duplicate declaration; also a `fn` (top-level or nested) taking a prelude name, an intrinsic's (`getUnchecked` / `setUnchecked` / `narrowChecked`) or a SIMD constructor's (`f32x8`, …) | live | `error/msg/name.rs` |
| `E0004` | Cannot assign to immutable / access violation | live | `error/msg/access.rs`, `error/msg/name.rs` |
| `E0005` | Unhandled exception | live | `error/msg/exception.rs`, `hir_checks/exceptions/exception_check.rs` |
| `E0006` | Wrong number of arguments | live | `error/msg/access.rs`, `error/msg/concurrency.rs` |
| `E0008` | Break outside loop (a jump in a loop's own test, update or `for` init belongs to the enclosing loop) | live | `error/msg/flow.rs` |
| `E0009` | Missing return value (bare `return;` in a non-void function) | live | `error/msg/flow.rs` |
| `E0010` | Read of a possibly-uninitialized local (definite-assignment) | live | `error/msg/flow.rs` |
| `E0011` | An `@<name>` on a declaration, method, or field is not in the closed vocabulary `hir_builder::annotation` maintains, an axis annotation (`@float`, `@heat`, `@layout`) carries no value or one outside its closed set, or a `@link` names a field it does not have | live | `error/msg/annotation.rs` |
| `E0012` | A known annotation on a site it does not concern (`@layout` on a function, `@link` on a method, `@target` on a field, anything but `@target` on an `extern … from` block) | live | `error/msg/annotation.rs` |
| `E0013` | Continue outside loop | live | `error/msg/flow.rs` |
| `E0014` | Undefined type | live | `error/msg/flow.rs`, `error/msg/types.rs` |
| `E0015` | Method not found on type | live | `error/msg/access.rs`, `error/msg/exception.rs` |
| `E0016` | Field not found on type | live | `error/msg/access.rs` |
| `E0017` | Undefined namespace | live | `error/msg/access.rs` |
| `E0018` | Callee expression is not callable | live | `error/msg/access.rs` |
| `E0019` | Integer division by zero (literal RHS) | live | `error/msg/arith.rs` |
| `E0021` | Unreachable code after a terminator | live | `error/msg/flow.rs` |
| `E0022` | retired — was: instantiate abstract class (the `abstract` keyword was removed) | retired | — |
| `E0023` | retired — was: abstract method in a non-abstract class | retired | `error/code.rs` header |
| `E0024` | retired — was: non-abstract class leaves an inherited abstract method unimplemented | retired | `error/code.rs` header |
| `E0025` | retired — was: call statically resolves to an abstract method | retired | `error/code.rs` header |
| `E0026` | Class implements a trait but is missing one of its methods | live | `error/msg/oop.rs` |
| `E0027` | Static member reached with `.` instead of `::` | live | `error/msg/oop.rs` |
| `E0028` | Cross-crate item exists but is not `pub` | live | `error/msg/name.rs` |
| `E0029` | Class method signature does not match the trait contract | live | `error/msg/oop.rs` |
| `E0030` | Method called through a trait is not in its contract | live | `error/msg/oop.rs` |
| `E0031` | `share new` on a stdlib handle class (i64 handle can't be refcounted) | live | `error/msg/oop.rs` |
| `E0032` | Inheritance cycle — a class's `extends` chain reaches itself | live | `error/msg/oop.rs` |
| `E0033` | A class named in a `:` list (which lists the traits implemented); a base class is `extends` | live | `error/msg/oop.rs` |
| `E0034` | Plain `new T(...)` (owned, no refcount header) put into a `Shared<T>` slot: a binding, store, return, argument, field, payload | live | `error/msg/oop.rs` |
| `E0036` | Cross-crate item does not exist in the named dependency | live | `error/msg/name.rs` |
| `E0037` | Signed and unsigned integers mixed in one operation — the join is refused rather than resolved, because picking a side would silently decide the answer | live | `error/msg/arith.rs` |
| `E0038` | Unary `-` applied to an unsigned integer — the operation wraps and has an answer, which is why it is refused: the spelling says one thing and the value says another | live | `error/msg/arith.rs` |
| `E0039` | `share` / `unshare` on a payload that is not a class — the transition copies an object's fields behind a refcount header, and a primitive has none to copy; also an ownership verb given an operand of the wrong tier (`share` of a `Shared<T>`, `unshare` / `downgrade` of an owned object, `upgrade` of a `Shared<T>`) | live | `error/msg/oop.rs` |
| `E0040` | `super(...)` in a class that declares no base class — the call reaches the class above this one, and there is none | live | `error/msg/flow.rs` |
| `E0041` | `super(...)` where no class up the base chain declares a constructor — only a constructor written on a class is reachable, the compiler synthesises none | live | `error/msg/flow.rs` |
| `E0281` | mut<T> parameter declared but never mutated | live | `error/msg/ownership.rs` |
| `E0282` | a refcount operation on a non-`Shared<T>` operand; no lowering reaches it | retired | `error/code.rs` header |
| `E0283` | A read-only `self` receiver or parameter is mutated: a field or element write, a call to a `mut self` / `own self` method, or the parameter handed to a `mut` parameter of a callee, through one declared without `mut`, whatever its type (struct, class, array, `Shared<T>`, trait). Raised by `hir_checks/ownership/receiver_mut.rs` | live | `error/msg/ownership.rs` |
| `E0292` | `@vectorize(width: N)` requests a lane width the machine compiling the program cannot execute (`N` exceeds the host CPU's maximum lane count — the cap is read from the compiling machine whichever `--target` is given). Raised by `vectorize_width_unsupported`… | live | `error/msg/simd.rs` |
| `E0293` | Index proven out of bounds (literal or static range overflows). | live | `error/msg/bounds.rs` |
| `E0294` | Index proven negative. | live | `error/msg/bounds.rs` |
| `E0501` | `own<T>` consumed multiple times along a control-flow path. Refines E0280 with branch-awareness. | live | `error/code.rs`, `error/msg/ownership.rs` |
| `E0502` | A field's value handed to a new owner — directly, or through a local bound from the field (`let c = h.buf; new Wrapper(c)`) — while the object it was read out of still releases that field at teardown: two owners of one allocation, released twice. Points at the transfer, where the value left; a read of the vacated field afterwards is E0501. | live | `error/code.rs`, `error/msg/ownership.rs` |
| `E0504` | `own<T>` argument transferred from a binding the caller only borrowed. The caller can't move what it doesn't own. The same code refuses an `own self` method called through a `Shared<T>` handle, which lends its object and cannot give it away. | live | `error/code.rs`, `error/msg/ownership.rs` |
| `E0505` | Conditional consume: one branch consumed the binding, another reached past it without consuming, and a later read merges them into a `MaybeConsumed` state. | live | `error/code.rs`, `error/msg/ownership.rs` |
| `E0506` | Use after free — a binding read after `drop x` has dropped it; or a `drop x` on some paths only. | live | `error/code.rs`, `error/msg/ownership.rs` |
| `E0508` | Refcount imbalance. The count ran before the refcount nodes existed, so it could never fire. | reserved | `error/code.rs` |
| `E0509` | A launch (`spawn`, `Thread::run`, `Thread::create`) is handed something the caller keeps: the address of a caller-local (`spawn fn(&local, …)`), or a borrowed object — a non-`own` parameter, the borrowed receiver, a field read out of either, a local bound to one. The task can outlive the caller's frame, so it would read freed storage. | live | `error/msg/concurrency.rs` |
| `E0510` | Double consumption of the same handle — a `Future<T>` handle is a one-shot consumable, drained on the first `await f`, `f.timeout(ms)` or `await all fs`; through a copy, an array element, or a call that drains its parameter alike. | live | `error/msg/concurrency.rs` |
| `E0511` | A local of a `Closeable`-implementing class, or an `own` parameter of one, is left without a `close()` on some path that ends its life (a `return`, a `break` / `continue` leaving its block, the end of its block). The runtime resource (file descriptor, socket, mutex guard, …) would leak on that path. | live | `error/msg/ownership.rs` |
| `E0512` | Reserved slot — no factory mints it. `new T[n]` over a refcount- or destructor-bearing element type compiles safely: a refcount element always gets its per-element walk, a destructor-bearing one gets it against ownership evidence and leaks its elements without… | reserved | — |
| `E0513` | A `borrowed` / `mut` reference binding escapes the owner that lent it — returned from the function, or stored into a field; an owning field read out of one (`m.store`) escapes the same way when stored. A borrow is a second-class reference: only `own` /… | live | `error/msg/ownership.rs` |
| `E0514` | `drop p` where `p` is a parameter the callee only borrowed. The caller still owns the buffer and releases it at scope exit, so the callee's release is a double free the call site cannot learn about… | live | `error/msg/ownership.rs` |
| `E0517` | `for … of <expr>` iterable is none of a `Range<T>`, an array, or a class that declares an iteration protocol (`hasNext` / `next`, or `nextSlot` / `elementAt`). | live | `error/msg/flow.rs` |
| `E0518` | `for … of` over a `Range<T>` whose element type `T` is not an integer (e.g. a floating-point range `0.0..2.0`). The loop induction steps by 1 and is carried in an integer… | live | `error/msg/flow.rs` |
| `E0521` | `share x` where the function does not own `x` whole: a parameter it only borrows (`self` included), a local naming such a parameter's storage or held inside another binding, a field or an element. The counted handle would release an object something else still releases. Also `unshare s` where `s` holds a reference something else releases: a parameter (`own` included), a field or an element. | live | `error/msg/ownership.rs` |
| `E0601` | A trait bound `<T: Trait>` is not satisfied by the concrete type supplied at the call site (`save(socket)` where `Socket` is not `Serialize`). The diagnostic points at the… | live | `error/msg/oop.rs` |
| `E0602` | A `match type` arm marked `unsupported "msg"` is selected — either by a concrete scrutinee or at a generic instantiation. Raised in sema so the residual `Error` node never… | live | `error/msg/oop.rs` |
| `E0603` | A generic free function call cannot infer a type parameter from its arguments — the parameter appears only in the return type (`fn make<T>() : T`) or in no inferable position,… | live | `error/msg/oop.rs` |
| `E0604` | A generic collection (`ArrayList<T>` / `HashMap<K, V>`, reconstructed from a carried Axle body) is instantiated with an owned / heap class element that carries a destructor, or with a `struct` that holds an array, an object or a `Shared<T>`.… | live | `error/msg/oop.rs` |
| `E0605` | A trait with no implementors anywhere in the program is used as a value type (parameter / field / return / local). Trait dispatch selects the concrete body by the receiver's… | live | `error/msg/oop.rs` |
| `E0606` | A class satisfies a trait bound `<T: Trait>` only through *structural* conformance (its method shapes match) yet leans on a trait *default* for at least one method it omits,… | live | `error/msg/oop.rs` |
| `E0608` | A non-generic free function is called with explicit type arguments (`f<i32>()` where `f` declares no type parameters). The turbofish form is only meaningful for a generic… | live | `error/msg/oop.rs` |
| `E0609` | An `exception` declaration names a trait after its base. A throwable is matched by `catch` through its `subclass_closure` and keeps its `__type_id` in a trailing slot, where trait dispatch reads a leading one… | live | `error/msg/oop.rs` |
| `E0610` | A trait some call site dispatches through has a stdlib handle-class implementor. A handle class's instances are `i64` registry indices with no header for the dispatch switch to read,… | live | `error/msg/oop.rs` |
| `E0700` | A lambda the closure lowering does not cover — `async (params) => body`, one referencing `self`, or a nested capturing closure — is rejected at sema time with a span. Every other lambda lowers (non-capturing to `HirExprKind::FnValue`, capturing to `HirExprKind::Closure`). | live | `error/msg/unsupported.rs` |
| `E0701` | Async block at expression position not yet implemented. `spawn fn(...)` and awaiting the `Future<T>` it mints are supported; `async { … }` blocks are not. | live | `error/msg/unsupported.rs` |
| `E0705` | A type declaration (`class` / `exception` / `struct` / `enum` / `trait` / type alias) inside a function body, or a `use`, variable declaration or destructuring binding where a body statement cannot hold one — only nested `fn` is lifted to a top-level item. | live | `error/msg/unsupported.rs` |
| `E0707` | Raw-pointer operation outside an `unsafe { … }` block — dereference of a `ptr<T>`, or a `i64 ↔ ptr<T>` cast. Confines the unchecked surface so it is grep-exhaustive in `unsafe`. | live | `error/msg/memory.rs` |
| `E0708` | `getUnchecked` / `setUnchecked`, or an unchecked word access (`getU32BEUnchecked`, …) — a bounds-guard-skipping access — used outside an `unsafe { … }` block. Keeps the unchecked-index surface confined to `unsafe`, like E0707. | live | `error/msg/memory.rs` |
| `E0709` | A trait-typed field (`source : Trait`, incl. `own` / `shared` spellings) whose trait has a genuine (non-box) class implementer. The field storage lowers to a plain object… | live | `error/msg/unsupported.rs` |
| `E0710` | `spawn` cannot schedule a `#[axle_native]` function — the Rust-side ABI does not match the spawn thunk's argument unpack. | live | `error/msg/unsupported.rs` |
| `E0711` | `spawn` cannot schedule a method on a stdlib handle class (the receiver is the class's `i64` registry handle, not an object pointer). | live | `error/msg/unsupported.rs` |
| `E0712` | `spawn new T(...)` is not supported when `T` is a stdlib handle class — its constructor answers an `i64` registry handle, which the spawn thunk's constructor sequence does not build. | live | `error/msg/unsupported.rs` |
| `E0713` | `spawn` requires a direct function / method call or `new ClassName(...)`. Constructor / builtin / lambda / import targets are not lowered. | live | `error/msg/unsupported.rs` |
| `E0714` | `f32x8.frobnicate()` — method name not in the SIMD builtin table for the given vector type. | live | `error/msg/simd.rs` |
| `E0715` | `f32x8.fma(a, b)` — wrong number of arguments for a SIMD vector builtin. | live | `error/msg/simd.rs` |
| `E0716` | `f32x8.fma(i32, f32x8, f32x8)` — argument type doesn't match the SIMD builtin's expected signature. | live | `error/msg/simd.rs` |
| `E0717` | `f32x8(1.0, 2.0)` — literal-list constructor lane count doesn't match the vector type's `lanes`. | live | `error/msg/simd.rs` |
| `E0718` | `i32x4.fma(a, b, c)` — FMA / float-only op invoked on an integer-lane vector. (Promotes the codegen-side `SIMD_FMA_INTEGER_VECTOR` `internal_err` to a sema-time diagnostic.) | live | `error/msg/simd.rs` |
| `E0719` | Wrong consumption verb across the two concurrency worlds: `await` on a `Thread` (a thread is joined, not awaited) or `.join()` on a `Future<T>` (a future is awaited, not joined). | live | `error/msg/concurrency.rs` |
| `E0720` | A top-level global (`const` / `let`) lacks a constant initializer, or its initializer is not a constant expression. Top-level constants fold from literals, operators over constants and other constants; a call, a non-constant name (the message names the constant that read it; a file-scope `var` is one) or a cycle is refused… | live | `error/msg/globals.rs` |
| `E0721` | `await` inside a loop in an `async fn` body — the flat loop+dispatch machine cannot re-enter a structured loop. | live | `error/msg/async_rules.rs` |
| `E0722` | `await` inside `defer` / `try` / `synchronized` in an `async fn` body — the protected scope would fire at every suspension. | live | `error/msg/async_rules.rs` |
| `E0723` | `async fn main` — the entry point cannot be a coroutine. | live | `error/msg/async_rules.rs` |
| `E0724` | Retired wire slot, kept so the codes above it do not shift: `spawn` of an `async fn` is a supported composition, and no site emits it. | retired | — |
| `E0725` | Arena allocation in an `async fn` body — the arena resets at every exit and a suspension is an exit. | live | `error/msg/async_rules.rs` |
| `E0726` | `async fn` without a suspension point — a one-state machine is a plain function paying coroutine overhead for nothing. | live | `error/msg/async_rules.rs` |
| `E0727` | retired — was: `movemask` over more than 32 lanes; the mask word widens to `i64` | retired | — |
| `E0728` | `await` on a non-`Future` operand — `await` takes a `Future<T>`, and only a call to an `async fn` or a `spawn` yields one, so awaiting an already-resolved value (e.g. the result of `t.timeout(ms)`) has no handle to consume… | live | `error/msg/concurrency.rs` |
| `E0729` | A launch handed a `Future<T>` (in its operand, at any depth), or `spawn` / `await` / `t.timeout(ms)` / `Async::all` of a value whose result type cannot ride the uniform `i64` handle ABI — the launch thunk widens the target's return to `i64` and the consuming verb narrows it back; a synchronous `Thread` entry's result is released on the worker, never carried, so it is not gated; an `async fn` entry's crosses its coroutine's handle and is… | live | `error/msg/concurrency.rs` |
| `E0730` | A lambda parameter's type cannot be inferred: it is untyped and the lambda is not in a position that supplies an expected function type (a call argument against a `(T, T) => …`… | live | `error/msg/unsupported.rs` |
| `E0731` | A lambda captures an owning / non-scalar value by value (Stage 1 captures only by-value scalars). Hint: pass it as a parameter. | live | `error/msg/unsupported.rs` |
| `E0732` | a lambda capturing a `Shared<T>` value; the capture is co-owned into the environment, so nothing fires | retired | `error/code.rs` header |
| `E0733` | An assignment writes to a captured variable — captures are by value, so the write would not be visible outside the lambda. | live | `error/msg/unsupported.rs` |
| `E0734` | A capturing closure flows into `spawn` (directly, or in a field of a value handed to it) or is held live across `await` — its environment could outlive the creating frame. | live | `error/msg/unsupported.rs` |
| `E0735` | A `...expr` spread element appears outside an array literal (not an element of `[ … ]`, a `+` operand, or a `.concat` argument). Hint: wrap it in `[ … ]`, or drop the `...`. | live | `error/msg/types.rs` |
| `E0736` | A spread / `+` / `.concat` operand is not an array `T[]`. Hint: spread only applies to arrays. | live | `error/msg/types.rs` |
| `E0737` | An array spread / concat would copy elements whose type owns a resource (a class with a destructor or an owned heap field), so a copy would create two owners → double free.… | live | `error/msg/types.rs` |
| `E0738` | `Async::all(x)` / `await all x` where `x` is not a `Future<T>[]` (not an array, or an array of a non-`Future` element type). Hint: pass an array literal or variable whose element type is `Future<T>`. | live | `error/msg/types.rs` |
| `E0739` | `Async::all` called with the wrong number of arguments — it takes exactly one (the futures array). Hint: call it as `Async::all(futures)`. | live | `error/msg/types.rs` |
| `E0740` | A constructor may leave a non-nullable heap field (`Shared<T>` / `Weak<T>` / owned object / array / string) unassigned on a path that completes construction — the field is then… Also its degenerate case: a class that declares **no** constructor, reported at each such field's declaration | live | `error/msg/flow.rs` |
| `E0741` | `ClassName { field: value, ... }` brace-initialisation applied to a class (or exception): a class carries a runtime type tag and a constructor that brace-init cannot populate,… | live | `error/msg/oop.rs` |
| `E0742` | A class declares a base whose field layout could not be resolved, so the derived class cannot be laid out: composing without the base shifts every own field down by the number… | live | `error/msg/oop.rs` |
| `E0743` | `Name { … }` brace literal omits one or more of the struct's fields — an omitted slot keeps its zero value, which reads as **null** for a `string`, an array or an object reference and faults on the first read | live | `error/msg/oop.rs` |
| `E0744` | `Name { f: a, f: b }` names the same field twice — both writes reach one slot, so which value survives depends on emission order | live | `error/msg/oop.rs` |
| `E0745` | An argument label that does not annotate its own position: a name written in front of a different parameter, one that matches no parameter at all, or one at a call whose declared parameters are not reachable (a variadic builtin) | live | `error/msg/access.rs` |
| `E0746` | retired — was: a class field declaring a default. A class field's `= expr` runs as the constructor's prologue, so the form it refused is the form it describes | retired | `error/code.rs` header |
| `E0747` | `Name { … , ..base }` where `base` is not a `Name` — the spread reads each unsupplied field out of the base *by index* | live | `error/msg/oop.rs` |
| `E0748` | A function value cannot become a C function pointer. Four messages, because the fix differs: it **captures**, it **can throw**, it is **`async`**, or it is not a **named** function this program declares (a binding or field that merely holds one) | live | `error/msg/layout.rs` |
| `E0749` | A field of an `extern "C"` record has a type the other side has no declaration for — a `string` (`{ ptr, len }`), a class reference, a `Shared<T>` handle, a trait object, a bounded integer (`i32<0..28>`) | live | `error/msg/layout.rs` |
| `E0750` | An `extern "C" class` that something inherits from — a class with a subclass earns the leading `__type_id` word, which shifts every field after it | live | `error/msg/layout.rs` |
| `E0751` | `@layout(packed)` on a record carrying no `extern "<abi>"` marker — padding is only observable to something outside the program, and without the marker nothing outside is promised anything | live | `error/msg/layout.rs` |
| `E0752` | `sizeof<T>()` / `offsetof(T, f)` on a type whose layout is not promised — an ordinary type is packed by a heuristic free to improve, so its size and offsets are a decision, not a contract | live | `error/msg/layout.rs` |
| `E0753` | An exported `extern "C" fn` names, in a parameter or its return, a type only the Axle runtime can interpret | live | `error/msg/layout.rs` |
| `E0754` | `let (a, b) = e;` where `e` is not a tuple — destructuring reads elements by position, and only a tuple has them; also a name list in `for … of` over a range or an array, which bind one value per pass | live | `error/msg/tuple.rs` |
| `E0755` | `let (a, b) = e;` where the name list and the tuple have different lengths — refused rather than filled or truncated | live | `error/msg/tuple.rs` |
| `E0756` | `use std::a::b::name;` where neither `std/a/b` nor any module below it exports `name`. Two messages: the symbol's real home when it has one, a spelling hint when nothing declares it anywhere | live | `error/msg/name.rs` |
| `E0757` | A `@target(…)` predicate that cannot be read — an unknown axis, a value that axis does not have, a positional argument, or a `feature` gate | live | `error/msg/target.rs` |
| `E0758` | A class declares a `static fn` and an instance method under one name, both taking the same number of written arguments — `C::m(…)` builds a receiver and calls the instance one, so the static body is unreachable. A different arity is an ordinary overload and is accepted | live | `error/msg/oop.rs` |
| `E0759` | `Template::method(…)` on a generic class given no type arguments — only an instantiation carries bodies, so the call named a symbol nothing defines and LLVM refused the module with no span. `Template<Arg>::method(…)` is the form that writes | live | `error/msg/oop.rs` |
| `E0760` | A `struct` field default that the expression alone does not settle — a name, a call. The default is lowered at each literal's site, so one reading `g` takes whatever `g` means there. An array literal is accepted: it is settled by its spelling, each construction allocates its own buffer, and the struct's synthesised destructor releases it. A class field is unaffected: its default runs in the constructor | live | `error/msg/oop.rs` |
| `E0761` | `a == b` where an operand is an aggregate — a `struct`, a tuple, a fixed-size `T[N]`, a SIMD vector, a function value (code address plus captured environment), or a `T \| null` over one against anything but the bare `null`. Equality lowers to a comparison of two words (a numeric compare, a pointer identity, a string's contents, an enum's tag) and an aggregate is none of those. Sema accepted the pair and codegen's scalar core reported an internal error instead | live | `error/msg/types.rs` |
| `E0762` | An allocation whose compile-time element count describes no buffer: negative, or a count whose `header + count * sizeof(elem)` total leaves `u64`. A constant count is folded while compiling, so no runtime guard can be in front of it — `count * sizeof(elem)` on a negative count reads the count's `i64` as an unsigned byte count and overflows into codegen's internal error. Two messages: the negative count names itself, the oversized one names the element and its byte size | live | `error/msg/bounds.rs` |
| `E0763` | A word-access intrinsic (`getU32BE`, `setU16LE`, …) whose buffer is not a byte-array place: an element other than `u8` / `i8`, a type with no length, or an expression that is not a variable or field. The span guard reads the buffer's length and the access its address — two reads of one buffer that must not evaluate it twice, and binding a computed buffer to a temporary would hand the array to ownership as a second owner. Two messages: the type, and the non-place | live | `error/msg/memory.rs` |
| `E0764` | A native binding to a symbol the runtime catalogue declares (`abi::runtime_fn`), or an `extern "C"` export defining one, whose arity, a parameter or its return contradicts that row. Codegen declares a catalogued symbol from its row and can only refuse the pair as an internal error with no span; the check judges only a type whose machine shape is certain, and stays silent elsewhere | live | `error/msg/layout.rs` |
| `E0765` | A field of `self` handed to a new owner while `self` keeps it — a consuming argument, a consuming constructor argument, or a store into a place that outlives the binding. `self` has no slot in the flow lattice, so the transfer is refused where it is written | live | `error/msg/ownership.rs` |
| `E0766` | A `Shared<T[]>` the shared tier cannot hold: `share` of an array not allocated inside the call, an element type that owns something or holds a SIMD vector wider than 16 bytes, or `unshare` on one | live | `error/msg/memory.rs` |
| `E0767` | An `async fn` body calls an ordinary function whose frame parks — at an `await`, a `synchronized` entry or a native declared `@wait(parks)` — its own, or one of a function it calls at any distance; or enters `synchronized` itself. A plain awaiting function drives the event loop from its own native frame, so nested in a machine the two would share one stack with no suspend point between them: the shape `E0721` / `E0722` refuse written inline, reached through a call or a `new T(args)` constructor. A `spawn`'s target and an `async fn` callee are exempt; a call target the compiler cannot name is refused in the `async fn` body too, transitively, while an ordinary frame keeps reading the same site as not suspending — which is what lets it call through a function value. A teardown the compiler inserts is a call too: a destructor that parks, run at a scope exit of the `async fn` (a stack-promoted or owned object's, or the last `Shared<T>` release), is refused at the cleanup's site, and a plain function holding such a cleanup parks its callers transitively. Seven factories: the parking frame (named or not), the parking constructor, the parking destructor, the `synchronized` entry, and the two unnameable-target refusals. `spawn` the call, or declare the callee `async fn` and `await` it | live | `error/msg/async_rules.rs` |
| `E0769` | A task borrows a local its launching function keeps — the launch left the argument `Lent`, because the function still names it or the target may hand back a value naming it — and the task's handle is lost: it leaves the function (returned, stored outside its locals, put in a struct, handed to a callee that keeps it), or it dies with the frame unread on some path out (an early `return`, a `throw` outside every `try`, the end of the body), which nobody joins. Either way the value's owner is gone while the task may still be reading it. A direct call to an `async fn` is a launch too, though it carries no handover stamp: the borrowed locals are the arguments the callee captures only for being `async` whose result may name their storage. Any body, not only an `async fn`'s. Both factories: the leaving handle and the abandoned one. Declare the target's parameter `own`, or `await` the handle on every path out | live | `error/msg/async_rules.rs` |
| `E0770` | A `synchronized` operand is not a reference to an object. The monitor is keyed on the operand's **address**, so a value with no address to name cannot key one — the block would take a monitor no other code can reach and exclude nothing. A stdlib lock class is the natural mistake: `ReentrantLock`, `ReadWriteLock` and `Semaphore` are handles, so the operand keys on the handle rather than on the lock their own `lock()` takes. Pass the object the section guards, or take a lock through its own method | live | `error/msg/async_rules.rs` |
| `E0772` | `===` / `!==` on an operand that is a value — a number, `bool`, `char`, `string`, enum, struct, tuple or `T[N]`. `===` is reference identity (same object, array, `Shared<T>`, `Weak<T>`, trait object, or a nullable of those); a value has no identity, so the hint offers `==` / `!=` | live | `error/msg/arith.rs` |
| `E0773` | An inline `T[N]` place initialised by a fill that is not a constant. The place holds its `N` elements itself, so the initialiser becomes `N` copies of the fill, and a fill that reads or calls would run that many times. | live | `error/msg/types.rs` |
| `E0774` | `new C(…)` (or `super(…)`) against a class that declares several constructors, where more than one accepts the arguments — resolved by arity then by argument type, an argument the compiler would widen reaches every candidate that accepts the wider type (`new C(n)` with `n : i32` against `(i32)` and `(i64)`). Refused rather than picked by declaration order. The message names the candidates. Both the `new` and the `super` resolution raise it | live | `error/msg/oop.rs` |
| `E0775` | A `print` / `println` argument whose type has no rendering — see [E0775](codes/types-and-members.md#e0775--print-of-a-type-with-no-rendering) | live | `error/msg/access.rs` |
| `E0776` | A struct pattern with fields against a value-type `struct` scrutinee — see [E0776](codes/types-and-members.md#e0776--struct-pattern-on-a-value) | live | `error/msg/flow.rs` |
| `E0777` | A derived constructor that may complete without reaching `super(...)` where the base set has no zero-argument entry — see [E0777](codes/types-and-members.md) | live | `error/msg/flow.rs` |
| `E0778` | A second top-level `extern "C" fn` binding one uncatalogued C symbol — see [E0778](codes/types-and-members.md#e0778--one-c-symbol-one-binding) | live | `error/msg/layout.rs` |
| `E0779` | Retired: an impl block written inside a trait naming another trait. A block is written at module level (`impl Trait for Type`), and the trait it names is the one it gives | retired | `error/code.rs` |
| `E0780` | An `impl` block giving a generic trait, or naming one with type arguments. The contract names its type parameters and a generic bound does not bind its arguments yet | live | `error/msg/oop.rs` |
| `E0781` | An impl-block method naming a method the trait does not declare | live | `error/msg/oop.rs` |
| `E0782` | A required trait method with neither a method in the block nor a default body | live | `error/msg/oop.rs` |
| `E0783` | One type given one trait by two impl blocks | live | `error/msg/oop.rs` |
| `E0784` | An impl-block target that cannot carry one: a type the crate declares (it names its traits in its own header), a class, a trait, a nullable, a type parameter, or an array of one | live | `error/msg/oop.rs` |
| `E0785` | A bare `value.method()` whose method two traits give the value's type. The message names the qualified call, `Trait::method(value)` | live | `error/msg/oop.rs` |
| `E0786` | One method written twice in one impl block | live | `error/msg/oop.rs` |
| `E0787` | `new unzeroed T[n]` outside an `unsafe { … }` block: its slots are left unwritten, so the block is where the program signs for writing each one before it reads it | live | `error/msg/memory.rs` |
| `E0788` | A method taking `own self` returns a field of the consumed receiver (directly, through a local, or from a conditional branch) while the class's teardown runs a user-written `drop()`, itself or through a base. The move withholds the owner's teardown, so the `drop()` would be skipped | live | `error/msg/ownership.rs` |
| `E0789` | `share` of a `struct` or `enum` *value* (a nullable of one included): a value has a single owner and no pointer to move behind a refcount header. A struct allocated with `new` is a pointer and is unaffected; declare a `class` to share a value | live | `error/msg/oop.rs` |
| `E0790` | A float (`f32` / `f64`) as the key of a hashing collection (`HashMap<f64, V>`, `HashSet<f32>`): `NaN != NaN` and a float's identity is its rounding, so a stored key could never be found again. Raised at the instantiation | live | `error/msg/oop.rs` |
| `E0791` | A carried-body collection (`HashMap` / `ArrayList` / `HashSet`) instantiated with a `T \| null` over a `struct` or `enum`: its readers answer `V \| null`, so a stored null and an absent entry would be one answer with no single representation | live | `error/msg/oop.rs` |

| `E0792` | A function with a `mut` struct parameter named as a function value (`apply(bump, a)`): the parameter takes the caller's struct by address, and a call through a value passes every argument by value, so the write would land in a copy | live | `error/msg/unsupported.rs` |
| `E0793` | A `mut` struct parameter of a function that has no caller storage to write: a constructor, an `async fn`, an `extern "C"` function, a lambda, or the target of a `spawn`. Such a function takes every struct by value, so the body would write a copy and the caller's value would stay as it was | live | `error/msg/ownership.rs` |
| `E0794` | A struct that holds an array, an object or a `Shared<T>` read whole out of a place into a second one — a `let`, a store, a literal's member, a returned field, an argument to an `own` parameter — with neither `copy` nor `own` written: the line would leave two values naming one buffer | live | `error/msg/ownership.rs` |
| `E0795` | A `copy`, `own` or `mut` where the gesture has no meaning: an operand with nothing to copy, hand over or write, an `own` of a struct's field or element (only a binding can be dead), a marker over a temporary or outside a call's arguments, and a gesture written for a parameter that does not claim it (one that only reads, or that claims the other right) | live | `error/msg/ownership.rs` |
| `E0796` | A `copy` of a struct holding a field nothing duplicates: an object whose class declares no `clone()`, a function value, a `Weak<T>`, a nullable struct. The message names the field and its type | live | `error/msg/ownership.rs` |
| `E0797` | A `mut` parameter of a number, a `bool`, a `char`, a `string` or an enum: nothing reaches the caller through it | live | `error/msg/ownership.rs` |
| `E0798` | A call that does not grant what its parameter claims: a place given to a `mut` parameter without `mut`, or to an `own` parameter (of an object, an array or a `Trait`) without `own`. The message names the word | live | `error/msg/ownership.rs` |
| `E0799` | A `var` read out of a place without `copy`, then written in part: the write changes the copy only | live | `error/msg/ownership.rs` |
| `E0800` | An `impl` block giving a trait the crate does not declare — the orphan rule: a block gives a trait of this crate to a type declared elsewhere | live | `error/msg/oop.rs` |
| `E0801` | A method naming the trait it serves (`fn Score::v`) when the type implements no such trait, or the trait declares no such method | live | `error/msg/oop.rs` |
| `E0804` | A call reaching a stdlib generic body that compares, hashes or orders a value with no word (a struct, a tuple, a `T[N]`): refused at the call, never left to codegen | live | `error/msg/oop.rs` |
| `E0803` | A trait redeclaring a method of a trait it extends with another signature: a redeclaration restates the inherited contract | live | `error/msg/oop.rs` |
| `E0802` | One plain member answering two implemented traits that both declare the method: each trait gets its own `fn Trait::m` | live | `error/msg/oop.rs` |
| `E0805` | A bounded integer type whose window holds no value (`i32<5..5>`, `i32<9..3>`) | live | `error/msg/bounded.rs` |
| `E0806` | A bound of a bounded integer type that cannot serve: outside the values of its base type (`u8<0..300>`), or not an integer constant | live | `error/msg/bounded.rs` |
| `E0807` | A window written on a type that is not an integer (`f64<0..1>`) | live | `error/msg/bounded.rs` |
| `E0808` | A constant stored into a bounded slot that lies outside its window (`let x : i32<0..28> = 28;`) | live | `error/msg/bounded.rs` |
| `E0809` | A bounded integer written where no store checks it (a type argument, an element, a pointee, a function type's parameter, a nullable's payload), or a `++` / `--` / path-less compound assignment into a bounded slot | live | `error/msg/bounded.rs` |
| `E0810` | An integer intent method (`wrappingAdd`, `saturatingMul`, `checkedSub`, …) given an operand that is not the receiver's own integer type: an intent states what an overflow means for one width, so it never widens an operand | live | `error/msg/integer_intent.rs` |
| `E0811` | An integer intent method called with the wrong number of arguments (`wrappingNeg` takes none, the others one) | live | `error/msg/integer_intent.rs` |
| `E0815` | `T.from`, `T.clamp` or `T.exact` given an argument that is not a number (a `string`, a `bool`, a `char`, a nullable) | live | `error/msg/conversion.rs` |
| `E0816` | A member a primitive type does not have (`i32.WIDTH`, `f64.MAX`), or a primitive type written as a value | live | `error/msg/conversion.rs` |
| `E0817` | `T.from`, `T.clamp` or `T.exact` called with other than one argument | live | `error/msg/conversion.rs` |
| `E0818` | A conversion written on a type that is not an integer (`f64.clamp(n)`), or `from` on anything but an integer or `char` | live | `error/msg/conversion.rs` |
| `E0819` | `T.exact` given a float: a fraction is no integer, so the question is `T.from`'s | live | `error/msg/conversion.rs` |
| `E0820` | A value stored into a bounded integer slot that no guard proves inside its window: the contract is proven at compile time, never checked at run time | live | `error/msg/bounded.rs` |
| `E0821` | `as` written into a bounded integer type, which would skip the proof every store owes the window | live | `error/msg/bounded.rs` |
| `E0822` | A bounded integer on an `extern` declaration or an `extern "C"` function: a foreign caller is not held to the window | live | `error/msg/bounded.rs` |

## Numbers that are not slots

These appear in prose across the family pages but are **not** variants of
`ErrorCode`. They are historical numbers or design placeholders, not reserved
slots — claiming one requires adding the variant first, and nothing in the wire
protocol holds them.

| Number | Why it appears |
|---|---|
| `E0007` | gap in the E0001–E0021 range; no check claims it | retired | `error/code.rs` header |
| `E0020` | gap in the numbering, kept for symmetry with E0021; no emission site | reserved | `error/code.rs` header |
| `E0035` | a `use dep::NAME` of a non-`pub` global; it now binds and reads as private (E0028) | retired | `error/code.rs` header |
| `E0280` | a legacy alias for the ownership-flow family, superseded by `E0501` | retired | `error/code.rs` header |
| `E0295` | an opt-in strict bounds check, never allocated | reserved | `error/code.rs` header |
| `E0503` | no rule: the live flow set is E0501, E0502, E0504, E0505, E0506 | reserved | `error/code.rs` header |
| `E0507` | an unreachable-`free` rule, which needs a reachability analysis the flow walk does not perform | reserved | `error/code.rs` header |
| `E0520` | `unshare` of a `Shared<T>` whose uniqueness is not provable | reserved | `codes/ownership-and-bounds.md` |
| `E0522` | `share` of a value already consumed on this path | reserved | `codes/ownership-and-bounds.md` |
| `E0526` | the dynamic-array alias case, handled conservatively by the cleanup pass | reserved | `codes/ownership-and-bounds.md` |
| `E0607` | a future monomorphisation diagnostic | reserved | `error/code.rs` header |
| `E0702` | a slot held for a future language-feature family | reserved | `error/code.rs` header |
| `E0704` | no variant, no factory: the number is not a slot | not a slot | `codes/unimplemented.md` |
| `E0706` | no variant, no factory: the number is not a slot | not a slot | `codes/closures-and-arrays.md` |
| `E0703` | reserved beside `E0702`, not yet assigned | reserved | `error/code.rs` header |
| `E0812`–`E0814` | skipped between the integer-intent codes (`E0810`, `E0811`) and the primitive-member family (`E0815`…), so those numbers do not shift | reserved | `error/code.rs` |
| `E0768` | reserved beside `E0767`, so the codes after it do not shift | reserved | `error/code.rs` header |

The distinction matters when allocating: a number in this list is free, and a
number in the table above is not.

## Implementation — adding a code

1. Allocate the variant in `axle_sema::error::code::ErrorCode`. **Keep the slot's first-line comment** — the table above is generated from it.
2. Add the named factory in `crates/2-sema/axle_sema/src/error/msg/<topic>.rs` — never inline `format!` at the diagnostic site (CONV-008).
3. Wire the check in `crates/2-sema/axle_sema/src/hir_checks/`, or the `hir_analyses/` / `hir_passes/` that owns the rule.
4. Add a fixture in `tests/samples/compile_fail/`.
5. Add the detail to the matching page under [`codes/`](codes/).

## Limits

- **The table records where a code is *minted*, not every site that can raise it.** A factory called from three checks shows the factory's module.
- **Status is derived from the presence of a factory**, so a code minted only from a test reads as reserved — which is the honest reading: no user program reaches it.
- **A code whose reachable population is the standard library's own build has
  no `compile_fail` fixture, and step 4 above cannot be followed for it.**
  E0610 is the case: the shape it rejects — a trait dispatched to a handle-class
  implementor — needs a source that *declares* the conformance, which only a
  stdlib module can do, and the handle→trait coercion is already refused in user
  code (E0001). Its guard is a pair of unit tests over the check
  (`hir_checks::trait_handle_dispatch`) asserting both directions: the dispatched
  pair rejected, and the declared-but-never-dispatched one accepted. The second
  is not decoration — it is what keeps `Socket : Closeable` compiling, which
  E0511 reads to know an unreleased local is a leak.
- **Codegen errors are not `ErrorCode`s.** `CodegenError` is a separate typed enum with its own message factories; see [`codes/internal-and-codegen.md`](codes/internal-and-codegen.md).

## See also

- [`README.md`](README.md) — the 5 non-negotiable rules for writing a diagnostic
- `crates/2-sema/axle_sema/src/error/code.rs` — the authoritative enum
- `crates/3-codegen/axle_codegen/src/error/msg/` — codegen message templates

## Limits / Uncabled

| Item | State | Where it would plug in |
|---|---|---|
| The table is hand-maintained | No generator writes it. The enum and the wire table are checked by the compiler; the rows are checked by review. | A generator over `ErrorCode` and the factory files, run by `axle_doccheck`. |
| E0704 and E0706 | Not slots: no variant, no factory. | Claim the number by adding the variant, a factory and a sample. |
| E0292 cap | Read from the compiling machine, not from `--target`. | A per-target lane cap read from the port. |
| E0610 sample | No `compile_fail` fixture: the shape needs a stdlib module that declares the conformance. | The unit pair in `hir_checks::trait_handle_dispatch` is the guard. |

## Uncabled / Unwired

| Page says | Code does | Kind | Evidence |
|---|---|---|---|
| E0292 row and Limits row: the cap is read from the compiling machine, whichever `--target` is given | The cap follows the emitted target: `Compiler::simd_capabilities` is built from `--target`, `--target-cpu` and `--target-features`, and the CLI hands it to sema | contradiction (`.claude/docs/simd/target-features.md`, `.claude/docs/errors/codes/simd.md`) | `crates/3-codegen/axle_codegen/src/compiler/pipeline.rs` (`Compiler::simd_capabilities`) |
| Implementation step 1: the table above is generated from the enum | No generator reads `ErrorCode`; the page says at its top and in its Limits table that it is hand-kept | contradiction (the page itself) | `crates/2-sema/axle_sema/src/error/code.rs` (`ErrorCode`) |
| E0700 row: `async (params) => body` is rejected at sema | The parser builds every lambda with `is_async: false`, so no async lambda reaches sema | unwired (`.claude/docs/language/unimplemented.md` says the same) | `crates/1-frontend/axle_parser/src/expressions/lambda.rs` (`finish_lambda`) |
| E0731 row: Stage 1 captures only by-value scalars | A `Shared<T>` capture is co-owned and accepted; only other owning values are refused | wrong | `crates/2-sema/axle_sema/src/hir_builder/expr/ctrl/lambda_capture.rs` (`reject_capture`) |
| E0761 row: sema accepted the pair and codegen reported an internal error | A sema check refuses the comparison with E0761 before codegen runs | stale | `crates/2-sema/axle_sema/src/hir_checks/types/aggregate_equality.rs` (`AggregateEquality`) |
| Numbers table: a number in this list is free | The `error/code.rs` header says retired and reserved slots are never reused | contradiction (`error/code.rs` header) | `crates/2-sema/axle_sema/src/error/code.rs` (module header) |
| Numbers table has a two-column header | Every row carries four cells, so the renderer drops the status and source cells | wrong (markdown table) | `.claude/docs/errors/catalogue.md` (Numbers that are not slots) |
| E0003 row lists `getUnchecked`, `setUnchecked`, `narrowChecked` as the intrinsic names | `reject_reserved_fn_name` also refuses the word-access intrinsic names (`getU32BE`, …) | missing | `crates/0-base/axle_common/src/word_access.rs` (`WordIntrinsic`) |
| E0792 to E0796 rows, after the E0791 row | A blank line after E0791 ends the Every-code table, so the five rows render outside it | wrong (markdown table split) | `.claude/docs/errors/catalogue.md` (Every code table) |

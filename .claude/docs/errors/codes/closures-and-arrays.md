# Closures, array spread, and join

Lambda capture restrictions, the array spread / concat element-ownership rules, and the `await all` join surface.

## Lambda / closures (E0730-E0734)

Sema-time rejections on the Stage-1 capturing-closure surface — a
lambda whose captures are restricted to by-value scalars, and whose
environment must not outlive the frame that created it.

| Code | Trigger |
|---|---|
| E0730 | A lambda parameter's type cannot be inferred: it is untyped and the lambda is not in a position that supplies an expected function type (a call argument against a `(T, T) => …` slot, or a typed `let`). Distinct from E0700 / E0731. |
| E0731 | A lambda captures an owning / non-scalar value by value — Stage 1 captures only by-value scalars. Hint: pass it as a parameter. |
| E0732 | *(retired, never minted)* reserved against a lambda capturing a `Shared<T>` value; such a capture is co-owned into the closure environment (its refcount balanced by escape / drop-insertion), so no diagnostic fires. The wire slot is kept stable. |
| E0733 | An assignment writes to a captured variable — captures are by value, so the write would not be visible outside the lambda. |
| E0734 | A capturing closure flows into `spawn` or is held live across `await` — its environment could outlive the creating frame. Raised by `hir_checks::closure_capture`, run after the double-await check (`checks_schedule.rs`). A value with no environment is not refused: a bare function value (a named function, a lambda capturing nothing), or a local every write of which stores one. A launch operand that holds a function value inside a class, struct, tuple or array is refused at the operand (`function_value_in_launch_operand`): the closure crosses inside the value. |

**Reserved / referenced but never minted** :
- **E0702** — reserved, unassigned. It was held open for a `HirCallTarget::Import` codegen leak, on the reading that a `use` leaf resolving to no stdlib symbol became a deferred link-time import. It does not: a call to such a name is **E0002** at the call site, and lowering builds no `Import` target at all. A `std`-rooted path is still checked at the `use` line ([E0756](types-and-members.md#stdlib-import-paths-e0756)).
- **E0706** — retired. It was reserved for `HirExprKind::Global` reaching codegen while top-level globals were unlowered; codegen materialises top-level constants directly (a constant initialiser is required — see E0720 below), so the leak marker is gone.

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
[`../../concurrency/join-all.md`](../../concurrency/join-all.md).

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

## Generics and traits (E0601-E0610)

Monomorphisation-time rejections at the instantiation / call site.
See [`../../sema/typing/traits-and-generics.md`](../../sema/typing/traits-and-generics.md) for the full typing context.

| Code | Trigger |
|---|---|
| E0601 | A trait bound `<T: Trait>` is not satisfied by the concrete type argument supplied at the call site (`save(socket)` where `Socket` is not `Serialize`). The diagnostic points at the argument, not the generic definition. Satisfaction is by any of three paths — `class_implements`, the trait's `impl Self` table, or structural conformance. |
| E0602 | A `match type` arm marked `unsupported "msg"` is selected — by a concrete scrutinee or at a generic instantiation. Raised in sema (carrying the author's message) so the residual node never reaches codegen. |
| E0603 | A generic free function call cannot infer a type parameter from its arguments — the parameter appears only in the return type (`fn make<T>() : T`) or in no inferable position. Hint: supply it explicitly with a turbofish call `make<Type>(…)`. |
| E0604 | A generic stdlib collection (`HashMap` / `ArrayList` / `HashSet`, carried-body forms) is instantiated with a **by-value owned / heap class** element — one declaring a destructor or owning a heap field (`owned_element_in_carried_collection` in `stdlib_class/instantiate/bounds.rs`). Such an element has no per-element store-inc, so the instance would leak it. `Shared<U>` and `string` elements are **not** gated: the per-instance `instantiate::element_ownership` pass balances the co-owned `Shared<U>` stores and the synthesised destructor frees the stamped owned `string` slots (see [`../../memory/runtime/destructors.md`](../../memory/runtime/destructors.md) §"Generic stdlib collections"). Hint: use a value or primitive element type. |
| E0605 | A trait with no implementing class at all (neither a primitive `impl Self` nor a box) is used as a value / parameter / field type. Its set of vtable rows is empty, so a value typed as that trait has nowhere to dispatch — the guard rejects it here rather than letting codegen ICE on the empty `trait_dispatch_rows`. Hint: add a class that satisfies the trait, or an `impl Self`. |
| E0606 | A class satisfies a trait bound `<T: Trait>` structurally (it provides the required methods) but **omits a method the trait supplies a default for**, without declaring `: Trait`. A default body is grafted only for an explicit implementor, so the structural class would carry no vtable row for that slot and a bounded call would abort at runtime. Rejected here. Hint: declare `: Trait` on the class to inherit the default. |
| E0608 | A non-generic free function is called with explicit type arguments (`f<i32>()` where `f` declares no type parameters). The turbofish form only binds against a generic function's type parameters, so the arguments have nothing to bind. Hint: remove the `<…>`. |
| E0610 | A trait some call site **dispatches through** has a stdlib **handle-class** implementor. A handle class's instances are `i64` registry indices — the native side owns the object and the Axle value *is* the index — so they carry no leading header for the dispatch switch to read, and their methods declare the receiver `User(class)`, which lowers to `i64` while the call passes a pointer. Gated on the *pair*, not on the declaration: `Socket` / `SocketInputStream` / `SocketOutputStream` all declare `: Closeable`, which is what E0511 reads to know an unreleased local is a leak, and nothing dispatches through it. Without the gate the pair reaches `module.verify()` as a parameter-type mismatch on a mangled symbol, in whichever unit holds the call site rather than the one that wrote `implements` — so the check runs on the standard library's own build too. Its reach is one `HirProgram`: the stdlib's per-module blobs mean a trait declared in one module and dispatched from another is caught only when the dispatching module also names the handle class. Unreachable from user code, where the handle→trait coercion is already refused (E0001). |
| E0609 | An `exception` declares a trait supertype. A throwable carries its `__type_id` RTTI tag in a *trailing* slot (the fixed `ExceptionPayload` ABI), whereas trait dispatch reads the tag from the *leading* header slot — so the combination would read the first user field as the tag and miscompile. Rejected in sema (and re-asserted at codegen by the trait-dispatch invariant, which reads the tag from offset 0). |

**Reserved in this range** : E0604, E0605, E0606, E0608 and E0610 are minted (see the table above); only E0607 stays open for the generics / traits family. The reserved slot carries **no `ErrorCode` variant** (`axle_sema::error::code` has only the reserved comment). Some trait-correctness cases are already covered by existing codes, so no new code is minted for them:

- A **static** class method offered against an **instance** trait contract is reported as a missing body — **E0026** (`trait_conformance::signature_matches` rejects a receiver-less method, since trait dispatch prepends a receiver with no parameter slot).
- A trait-method **override / inherited signature mismatch** is **E0029** — conformance re-checks the full base chain, so an override whose signature drifts from the contract is caught.
- An exception that escapes a **trait-typed call** is **E0005** — the call site enforces the trait method's declared `!` set exactly like a direct call, and `trait_conformance` holds the implementation to that set so the two cannot disagree.

E0607 is earmarked for a future non-dyn-compatible `dyn Trait` diagnostic (the `dyn` fat-pointer itself is resolved-by-design — see `roadmap/README.md`). A value typed as a trait with **zero implementing classes** — whose empty `trait_dispatch_rows` could ICE at codegen — is caught upstream by **E0605**.

## See also

- [`../catalogue.md`](../catalogue.md) — the master index of every code
- [`types-and-members.md`](types-and-members.md) — Types, members, and declarations
- [`ownership-and-bounds.md`](ownership-and-bounds.md) — Ownership, bounds, and iteration
- [`unimplemented.md`](unimplemented.md) — Unimplemented language features and the unsafe gate
- [`concurrency.md`](concurrency.md) — Concurrency — dispatch, verbs, and async gates
- [`simd.md`](simd.md) — SIMD — vector method dispatch and loop hints
- [`internal-and-codegen.md`](internal-and-codegen.md) — Internal invariants and codegen errors

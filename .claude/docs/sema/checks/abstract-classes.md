# Abstract classes & methods (`abstract_methods`)

`abstract` marks a class as non-instantiable and a method as a bodyless
contract subclasses must fulfil. Because **Axle has no virtual
dispatch** — a method call is resolved statically on the receiver's
concrete type (`HirProgram::base_chain`, first match wins → a concrete
`FunctionId` → a direct LLVM call) — `abstract` cannot mean runtime
polymorphism. It is a *compile-time obligation*, and the value of the
feature is the static guarantee that every concrete class supplies a
body and that no call can ever land on a bodyless one.

## Surface

```axle
abstract class Biome {
    abstract fn surface() : i32;   //  no body: `abstract fn … ;`
    fn rank() : i32 { return 10; } //  concrete, inherited unchanged
}

class Dirt extends Biome {
    fn surface() : i32 { return 1; }
}
```

The parser stamps `is_abstract` on the `ClassDecl` (leading `abstract`,
routed to `parse_class_decl` from both the top-level dispatcher and the
class-member loop) and on the method `FunctionDecl` (`abstract fn`,
which takes a `;` like `native` and carries an empty body). Sema's
`hir_builder::function::convert_method` forwards the flag to
`HirFunction::is_abstract`. `abstract` + `native` is a parse error
(both claim "no body" for contradictory reasons).

## Diagnostics

| Code | Where | Rule |
|---|---|---|
| **E0022** | `hir_builder::expr::mem::allocation` | `new T(…)` on an abstract `T` — a contract has no body to run. Fires before ctor-signature checking, for every allocation shape (heap / shared / arena). |
| **E0023** | `hir_checks::abstract_methods` | An `abstract fn` declared in a non-abstract class. |
| **E0024** | `hir_checks::abstract_methods` | A non-abstract class inherits an abstract method without overriding it. |
| **E0025** | `hir_checks::abstract_methods` | A call statically resolves to an abstract method (a receiver typed as the abstract base). |

## The pass

`hir_checks::abstract_methods::check` runs in the `CheckRegistry` after
the HIR is fully lowered (so `HirFunction::is_abstract` and the class
method tables are settled), in two parts:

- **E0023 / E0024 — one walk.** For each non-abstract class C, the
  most-derived declaration of every method name reachable through
  `base_chain(C)` is examined (first-in-chain wins, mirroring call
  resolution). If that declaration is abstract, the diagnostic is E0023
  when C declared it itself, E0024 when an ancestor did.
- **E0025 — a `HirVisit` walk** over every user-function body. For each
  `HirCallTarget::Method { class, method }`, `resolve_method` is
  followed to its `HirFunction`; an abstract target is rejected.

## Why E0025 exists (the no-virtual-dispatch boundary)

With static dispatch, `let b : Biome = dirt; b.surface()` resolves on
the *static* type `Biome` → the abstract `Biome.surface` (no body),
**not** `Dirt.surface`. E0025 turns that silent trap into a diagnostic.
Two ways recover the override:
- **`is`-narrowing** — inside `if (b is Dirt) { … }` the base-typed
  binding is seen as `Dirt`, so `b.surface()` resolves to `Dirt.surface`
  and E0025 lifts (pinned by
  `compile_pass/oop/is_narrowing_method.axle`).
- **Concrete-typed binding/field** — hold each implementation in a
  `dirt : Dirt`, `grass : Grass`, … so `registry.dirt.surface()` is typed
  `Dirt` and resolves to the override directly.

For dynamic polymorphism through a base-typed receiver without a prior
`is`, model the contract as an `interface` (RTTI-backed dispatch) instead
of an abstract class — see the `interface_conformance` sibling below.

## Codegen

No codegen change. An abstract method is an empty-bodied function that
E0025 guarantees is never called; it is emitted as dead code (a default
return) and dropped by DCE, while its `FunctionId` slot keeps the
function table dense (the write-once / frozen invariant, CONV-027).
The flow checks (`reachable_return`, `bare_return`) skip abstract
functions — a bodyless contract has no path to terminate.

## Sibling: interface conformance (`interface_conformance`, E0026 / E0029)

The same per-class contract obligation for `implements` interfaces lives
in `hir_checks/interface_conformance.rs`, scheduled right after
`abstract_methods` in the `CheckRegistry` (`requires(AbstractMethods)` —
an abstract class is exempt, its override duty already diagnosed here). A
concrete class that names an interface in its `implements` list but omits
one of its methods raises **E0026** (`class_missing_interface_method`); a
provided method whose parameter or return types do not match the
interface contract raises **E0029**
(`interface_method_signature_mismatch`). Calling, through an interface,
a method outside its declared contract raises **E0030** during call
dispatch (lowering), not in this pass.

## See also

- [`../pipeline/overview.md`](../pipeline/overview.md) — where `abstract_methods` / `interface_conformance` sit in the check sequence
- [`../../errors/catalogue.md`](../../errors/catalogue.md) — E0022-E0030 detail

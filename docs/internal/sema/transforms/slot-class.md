# `slot_class` — binding storage-class annotation

**What.** `slot_class` stamps a **storage class** on every parameter and local: a
plain LLVM SSA value, or an entry-block `alloca` that can be read and written.

**Why.** Codegen reads the stamp and does not re-derive it.

**How to read it.** What `SlotClass` encodes, then the rules that force `Alloca`.

Module: `crates/2-sema/axle_sema_passes/src/hir_passes/memory/slot_class/`. The row is
the last of the post-check schedule, `PassTier::Optimise`. It runs after
`self_tail_call` and `auto_vectorize`, which can add reassignments, and after
`ptr_offset`, which can add address-of expressions.

## What `SlotClass` actually encodes

`SlotClass` describes **how a binding lives at the LLVM level**: an SSA register
or an entry-block alloca. It does **not** pick the allocator tier (stack, arena,
shared or heap). The tier is encoded in the
`HirExprKind::{StackAlloc, ArenaAlloc, SharedAlloc, HeapAlloc}` variant of the
binding's initializer.

```rust
// crates/0-base/axle_hir_core/src/verdict/abi/param_slot.rs
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum SlotClass {
    /// Read-only, non-address-taken — keep on the register.
    Direct,
    /// Mutated or `&`-taken — needs a real entry-block alloca.
    #[default]
    Alloca,
}
```

The two decisions sit on different nodes:

| Axis | Where it's encoded | Decides |
|---|---|---|
| Storage class | `HirParameter.slot_class` / `HirLocal.slot_class` | SSA value vs. entry-block alloca |
| Allocator tier | `HirExprKind::*Alloc` variant of the initializer | stack / arena / shared / heap |

`SlotClass` lives on the **binding**. The allocator tier lives on the
**expression** that produces the binding's initial value.

## Why last

The annotation must see the final statement shape. Two rows add writes to
bindings, and one adds address-of expressions:

- `self_tail_call` introduces shadow locals with reassignments, and its
  induction locals are reassigned as well. These must stay `Alloca`.
- `auto_vectorize` splits a loop into a main body and a scalar tail. Its
  induction local is reassigned by the main loop, so it stays `Alloca`.
- `ptr_offset` builds `&(base as ptr<i8>)[k]`. The root of an address-of chain
  is treated as address-taken, so the binding it roots stays `Alloca`.

The row also has to run after the escape promotion. An escape promotion that
ran later would leave a `HeapAlloc` where the verdict says `StackAlloc`. The
sema invariant `escape_runs_before_slot_class` in
`crates/2-sema/axle_sema/tests/invariants.rs` pins that order.

## How the analysis decides

`MutationVisitor` walks each function body once. It collects the parameters and
locals that are **mutated** or **address-taken**:

- **Mutated.** The lvalue of an assignment, a compound assignment or an
  increment writes into the binding's own slot. A write to a field or element is
  charged to the root binding, unless the receiver is a pointer-like value. A
  pointer-like receiver's pointee is not part of the slot. A write through a
  dereference changes only the pointee, so it charges nothing.
- **Address-taken.** `&x`, `&p[i]` or `&p.field` marks the root binding of the
  chain, because the address can be used to write through.

Which expressions write, and which binding a write reaches, is not decided
here. `axle_hir` classifies every expression kind once
(the `write` method of the expression kind) and projects a write to a binding at a named depth
(`ExprWrite::binding(WriteReach)`):

| Reach | Asks |
|---|---|
| `Rebinding` | a changed name |
| `SlotBytes` | this pass's bytes-of-the-slot question |
| `Rooted` | any projection chain |

`MutationVisitor` asks `SlotBytes`; the other readers of
"which bindings are written" (`record_binding_write`, the unzeroed-allocation
fill proof) ask the same classification at their own depth.

The decision then differs for parameters and locals:

```text
parameter ──► passing != ByValue ?          ──yes──► Alloca
          └─► mutated or address-taken ?    ──yes──► Alloca
          └─► otherwise                     ───────► Direct

local     ──► mutated or address-taken ?    ──yes──► Alloca
          └─► !ty.fits_in_ssa_value() ?     ──yes──► Alloca
          └─► otherwise                     ───────► Direct
```

A by-address parameter (a `mut` struct, see
[`../../memory/ownership/aggregates.md`](../../memory/ownership/aggregates.md)) is
`Alloca` whatever the body does: its storage is the caller's, read and written through
the incoming pointer, so there is no register value to keep. A read-only address
parameter (`ByReadOnlyAddress`) is `Alloca` for the same reason, its storage being
the caller's copy.

`fits_in_ssa_value` (`axle_hir_core/src/ty/classify/storage.rs`) is checked for
locals only.

| Fits one SSA value | Does not, so `Alloca` |
|---|---|
| scalars, `char`, `bool`, `Unit`, `String`, a bounded integer | `Array`, tuple, range, `Vec` |
| `HeapOwned`, `HeapShared`, `HeapWeak`, `Borrow`, `ArenaRef`, `Ptr` | a user `struct` or `class` by value, a trait object |
| `Nullable`, and `Error` | a function type, `Future<T>`, a type parameter |

An aggregate needs a base pointer, because its field and element accesses lower
to GEPs.

The default is `Alloca`. An ad-hoc HIR fixture that bypasses this pass
therefore still compiles, unoptimised but correct. The pass only downgrades from
`Alloca` to `Direct`, and it never upgrades a binding back.

## Codegen consumption

- `functions/bind_params.rs` reads `HirParameter.slot_class`. For `Direct` it
  binds `ParamSlot::Direct(incoming)`, the LLVM parameter value verbatim. For
  `Alloca` it creates an entry-block slot initialised from the incoming value. A
  by-address parameter is the exception: its slot is the incoming pointer, with no
  spill, and `Direct` is refused for it as an internal error.
- `read/local.rs` exposes the stamp through `cg.current_local(id)`. A binding
  missing from the table answers `Alloca`, the safe default.
- `stmt/var_decl.rs` binds a `Direct` local straight to its initializer's SSA
  value, with no alloca, store or load. One exception applies: a local that owns
  an FFI string (`owns_ffi_string`) is forced to `Alloca` whatever sema said. Its
  exit-path free needs a stable address to load from.

Codegen never writes through a `Direct` binding. Asking for the address of one
is a sema bug, and it surfaces as an internal codegen error.

## See also

- [`escape-promote.md`](escape-promote.md): picks the allocator tier (heap to stack or arena), an axis orthogonal to this one
- [`overview.md`](overview.md): the full transforms pipeline
- [`../../memory/runtime/allocator-routing.md`](../../memory/runtime/allocator-routing.md): codegen-side tier dispatch

## Guards

- `crates/2-sema/axle_sema_passes/src/hir_passes/memory/slot_class/mod.rs` holds the
  unit tests: read-only locals and parameters downgrade to `Direct`; assigned
  locals, assigned parameters, address-taken parameters and an address-taken
  indexed receiver stay `Alloca`.
- `crates/2-sema/axle_sema/tests/invariants.rs` pins that escape promotion runs
  before this pass.

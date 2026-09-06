# IR construction kernel — guarded LLVM building

`axle_codegen_kernel` — the HIR-agnostic mechanism `axle_codegen` builds its lowerers on.

The crate is `#![deny(unsafe_code)]` — `deny` rather than `forbid` so exactly
three audited modules can carry an `#[allow(unsafe_code)]`, each for an operation
LLVM offers no safe path to:

- `builder/gep.rs` — inkwell marks `build_gep` / `build_in_bounds_gep` `unsafe`
- `builder/flags.rs` — no constructor builds an `add` carrying both `nsw` and `nuw`
- `metadata/distinct.rs` — a self-referential node needs an operand rewritten in place

The choice each one settles is *where* the `unsafe` lives: in one audited kernel
module, or re-derived at every back-end call site. Centralising it keeps the
guarded surface whole with no exception carved out of it.

## `builder` — `FnBuilder<'ctx, 'a>`

Holds the `Context` + `Builder` and exposes intention-named operations:

```
append / position / br / cond_br / unreachable / phi / alloca_in_entry / zero_of / …
```

### The guard: invalid-IR shapes rejected upfront

The guard that keeps generated IR well-formed: the invalid-IR shapes only a
downstream `module.verify()` would catch are refused up front as a typed
`IrError::Shape`:

- empty or type-mismatched φ
- any **second terminator** on an already-terminated block

### Fallible downcasts

The `expect_int` / `expect_float` / `expect_ptr` / `expect_struct` / `expect_vector`
downcasts are the fallible `IrResult` alternative to inkwell's panicking
`into_*_value()`: the caller states its operand-kind invariant and a mismatch
surfaces as the named `Shape` error, which `?` propagates.

`IrError::Shape { invariant, detail }` keeps both halves:
- `invariant: &'static str` — stable wording the back-end phrases its diagnostic around
- `detail` — datum only the kernel held: which symbol drifted, which slot exceeded arity

### Position scoping

**Emitting elsewhere in the function never moves the caller.** `alloca_in_entry`
and the `with_position_before` / `with_position_after` scopes run their excursion
on a *detached* builder. Nothing saves and restores an insertion point, because
inkwell exposes no `get_insert_position`: `get_insert_block` yields the block and
loses the position within it, so a save/restore helper silently promotes a
mid-block caller to the end of its block. `position_before` — the one operation
that can leave a builder mid-block — is therefore crate-private.

Two watchdogs enforce the funnel:
- `check_no_burst_builder.sh` — every IR op goes through `cg.ir()`, no raw `cg.mcg.builder`
- `axle_internal_lint` `panicking-downcast` — no panicking `into_*_value()` / `into_*_type()` in codegen

## `diamond` — φ-join for 2-way splits

`Diamond::seal` joins a 2-way control-flow diamond with a φ, handling both-live /
one-live / both-dead shapes. Decoupled from any HIR carrier: the caller lowers
each branch (reading the HIR) and hands in the resulting `(value, exit_block)`
pairs.

## `layout` — `AbiLayout`

Datalayout-driven size / alignment oracle a back-end queries for concrete `align N` /
`dereferenceable(N)` operands.

## `dense_map` — `DenseMap`

Monotone-`u32`-keyed id → slot store the back-end's per-function binding state
rides instead of a `HashMap` (direct indexing for ids minted in order).

## `globals` — module-global definition

Module-global definition (`get_or_define_tls_global`), the linkage / storage-class
plumbing a back-end would otherwise open-code against inkwell. Get-or-define,
like the sibling `get_or_create_internal_global`: a second call for one name
returns the first global instead of letting LLVM rename it `name.1` — two
thread-local slots where the caller means one is valid IR nothing else would catch.

## `attr_plan` — attribute set as data

An LLVM attribute set as **data**, computed before it is applied. Attributes come
from many independent facts (purity, nullness, escape, allocation shape, calling
convention), and a back-end that attaches each one where it derives it ends up
with a stamping chain whose order is tacit and whose result can only be inspected
by parsing the printed IR back.

`FnAttrPlan` splits derivation from effect: deriving yields a value a test can
assert on, applying is one step. An attribute landing on the wrong parameter slot
reads identically to one landing on the right slot in a substring search — which is
why the plan is a value.

## `builder::abi64` — uniform i64 ABI boundary

One value decides both directions of a uniform `i64` ABI boundary. A runtime that
hands every result through one `i64` slot (a task handle, a resumed coroutine
result) needs a widen and a narrow that are exact inverses; written as two
independent `match`es, their drift is a value silently corrupted across a thread
boundary, surfacing far from the site that encoded it.

`Abi64Encoding` makes `widen_to_abi64` / `narrow_from_abi64` two projections of
one enum, so a new encoding is a compile error in both — reciprocity becomes a
property of the type instead of a convention.

## `scoped_cache` — scope-tagged memoisation

Scope-tagged value caches, invalidated without a hand-kept list. A back-end
memoises SSA values it has materialised, and each cache is valid only within a
scope: an entry made in one block is a wrong answer in a block that one does not
dominate, and an entry describing memory is a wrong answer after a call that may
have written through an alias.

Hand-written, that is one `.clear()` per cache at every invalidation point,
enumerated from memory — and a cache left out of one enumeration is neither a
compile error nor a failing test, it is a stale value reused across a block
boundary.

## `strength_reduce` — integer division constants

The pure integer-division magic-multiply constants (`signed_magic_64`); the
number theory a back-end substitutes for a hardware `idiv`, IR-free.

## Error mapping

`IrError` maps back to `CodegenError` through one `From` on the codegen side
(structural violations render via `error::msg::ir_shape_violation`).

The decision of *what* to emit stays in `axle_codegen`; the kernel only assembles
the IR it is told to.

## See also

- [`../kernels.md`](../kernels.md) — the L0 kernels overview
- [`../crate-layout.md`](../crate-layout.md) — R-09 (L0 purity)
- `crates/3-codegen/axle_codegen_kernel/src/` — implementation

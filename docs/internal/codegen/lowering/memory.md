# Memory lowering — the index of allocation, addressing and release

**What.** Every allocation, field and index access, and teardown the program performs, lowered from sema's stamped decisions. This page is the index. Each question has its own page below.

**Why.** Memory bugs (leaks, double frees, out-of-bounds reads) are the costliest to find after the fact. Codegen emits the tier and the guard that sema chose, never a second decision. The pages are split by question so that a reader who needs one fact does not have to step over the others.

**How.** `alloc/` handles allocation and release. `mem/` handles addresses, field and index access, and bounds guards. `aggregates/array/` handles array layout and literals. The table routes each question to its page.

## Pages

| Question | Page |
|---|---|
| Which tier does an allocation get, and how is it built? | [`memory/allocation.md`](memory/allocation.md) |
| How is a field or an index address built, and what proves its `inbounds`? | [`memory/addressing.md`](memory/addressing.md) |
| Where does a bounds guard read its length? | [`memory/length-source.md`](memory/length-source.md) |
| What does `&place` name, and what is a `Shared<T>` payload address? | [`memory/address-of.md`](memory/address-of.md) |
| How is a dynamic array laid out, and how is its element sized? | [`memory/array-layout.md`](memory/array-layout.md) |
| How is a buffer, an object, a trait object or an enum payload released? | [`memory/lifecycle.md`](memory/lifecycle.md) |
| How do `own` and `Shared<T>` change hands, and how do weak references behave? | [`memory/transitions.md`](memory/transitions.md) |
| Why is a gather's cache hint a run-time test? | [`memory/prefetch-hint.md`](memory/prefetch-hint.md) |
| How is a whole loop replaced by one memset or memcpy? | [`bulk-idioms.md`](bulk-idioms.md) |

## The pipeline of a memory decision

```
HirExpr / HirStmt (sema-stamped)
        ├─ HirAllocStrategy ──┐
        ├─ HirIndexExpr.check ├─ codegen reads, emits no IR
        ├─ HirLenSource ──────┤
        └─ ownership fields ──┘
                 │
       hir_codegen dispatchers
                 │
          alloc / mem lowerers
                 │
            LLVM IR + calls
```

The dispatch reads stamped facts from the HIR, and the lowerers emit the IR
sequences those facts name. Sema decides the allocation tier, the null discipline
and the bounds-check elision. Codegen reads each decision off the HIR field and
does not re-derive it (CONV-001).

## The life of an allocation

```
site ──► allocation           tier from HirAllocStrategy or the HIR variant
          (allocation.md)     zero-init when requires_zero_init says so
   │
   ▼
use ──► address               field or index GEP, guarded by the length source
          (addressing.md,     inbounds only with a proof
           length-source.md,
           address-of.md)
   │
   ▼
release ──► free / drop       the release shape sema stamped
          (lifecycle.md,      a share copies the object into a shared block and
           transitions.md)    frees the owned source; an unshare reverses it when
                              the handle is the last reference
```

## Limits / Uncabled

| item | state | where it would plug in |
|---|---|---|
| release of locals a `try` withholds on an exception edge | built for a call site and a `throw` statement in a synchronous body. An allocation, an `await` and an `async fn` still leave the withheld locals unreleased when the exception leaves the frame | [`exceptions.md`](exceptions.md) |
| remaining allocation gaps | listed at the end of the page | [`memory/allocation.md`](memory/allocation.md) |
| remaining lifecycle gaps | listed at the end of the page | [`memory/lifecycle.md`](memory/lifecycle.md) |

## See also

- [`../pipeline/dispatch.md`](../pipeline/dispatch.md) — the dispatchers that route here
- [`../../memory/runtime/allocator-routing.md`](../../memory/runtime/allocator-routing.md) — runtime allocator design
- [`../../memory/tiers/heap.md`](../../memory/tiers/heap.md) — tier semantics
- [`../../sema/analyses/lowering-stamps.md`](../../sema/analyses/lowering-stamps.md) — what sema stamps

## Uncabled / Unwired

| Page says | Code does | Kind | Evidence |
|---|---|---|---|
| Limits row: an allocation still leaves a `try`'s withheld locals unreleased when the exception leaves the frame | a throwing constructor releases the locals live at `new C(…)`: `call_ctor` runs `emit_polled_unwind_check` on the allocation's unwind edge | contradiction (`exceptions.md`, `memory/allocation.md`) | `docs/internal/codegen/lowering/exceptions.md` ("Unwind-edge cleanups"); `docs/internal/codegen/lowering/memory/allocation.md` ("Common tail"); `crates/3-codegen/axle_codegen/src/hir_codegen/alloc/heap.rs` (`call_ctor`) |

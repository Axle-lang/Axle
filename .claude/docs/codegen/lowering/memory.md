# Memory lowering — `HirAllocStrategy` dispatch + GEPs + lifecycle

`hir_codegen/{alloc,mem}/` — all memory management goes through here.

| Page | Covers |
|---|---|
| [`memory/allocation.md`](memory/allocation.md) | allocation dispatch, strategy table, zero-init decision, invoke_ctor, construct-in-place |
| [`memory/addressing.md`](memory/addressing.md) | field GEP, safe field access, index GEP, receiver classification, bounds guard, length source, address-of |
| [`memory/lifecycle.md`](memory/lifecycle.md) | array free, element cleanup, tier resolver, element byte size SSOT, slot reclaim, ownership transitions, weak refs, lifetime intrinsics, null discipline |

## Pipeline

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

The dispatch reads stamped facts from the HIR; the lowerers emit the corresponding
IR sequences. Sema-stamped decisions (allocation tier, null discipline, bounds-check
elision) are read off the HIR fields, never re-derived by codegen (CONV-001).

## See also

- [`../pipeline/dispatch.md`](../pipeline/dispatch.md) — the dispatchers that route here
- [`../../memory/runtime/allocator-routing.md`](../../memory/runtime/allocator-routing.md) — runtime allocator design
- [`../../memory/tiers/heap.md`](../../memory/tiers/heap.md) — tier semantics
- [`../../sema/analyses/lowering-stamps.md`](../../sema/analyses/lowering-stamps.md) — what sema stamps

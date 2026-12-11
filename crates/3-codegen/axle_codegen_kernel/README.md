# axle_codegen_kernel

The back end's neutral core: the mechanisms a code generator needs that name
neither the language being compiled nor the library that emits the code.

The crate has **no dependency**. A mechanism that needs an LLVM value, a HIR
node or an ABI constant does not compile here, and that is the boundary.

## What it owns

| Namespace | Holds |
|---|---|
| `caches` | `DenseMap`, the vec-backed map for a monotone `u32` key; `BlockScoped` / `FnScoped`, a cache that states the scope it is valid for; `ScopedCacheSet`, which invalidates a group by declared scope and counts what it holds. |
| `unwinding` | `Floor`, `Pending`, `Termination`: the entries of a LIFO stack above a depth floor, released newest first. |
| `dispatch` | `BuiltinDispatcher`, `Arity`, `LowerFn`: a builtin id routed to the lowering registered for it, with its arity checked. |

## What does not belong

A mechanism whose shape is an instruction set's. A region that opens blocks and
joins them with a φ, a guarded GEP, an attribute plan: these are
`axle_codegen_llvm_kernel`'s, the LLVM kernel. The keys a cache is looked up by
(`SsaId`, `LlvmTypeId`) are LLVM identities and live there too.

## Guards

- `tools/watchdogs/check_layers.sh` refuses this crate an edge to the LLVM
  kernel, to `inkwell`, to `axle_common` and to the HIR.
- `tools/watchdogs/check_l0_purity.sh` holds its sources to no Axle name.

## See also

- `docs/internal/overview/kernels/codegen-core.md`
- `crates/3-codegen/axle_codegen_llvm_kernel/README.md`: the LLVM kernel

# Effects — may_throw + purity + termination

Three analyses computing function effects. Stored as fields on `HirFunction`. Consumed by codegen to attach LLVM attributes.

## `analyses/may_throw.rs`

Computes for each `HirFunction` whether it **can** throw (directly or via a transitive callee). Stored on `HirFunction.may_throw: bool`.

Codegen uses it to:
- Skip the `axle_has_exception()` post-call poll when `may_throw == false` (zero hot-path cost)
- Attach `nounwind` on the LLVM declaration when `may_throw == false`

## `analyses/purity.rs`

Computes **memory effects**:

```rust
pub enum MemoryEffect {
    None,        // memory(none) / readnone
    ReadOnly,    // memory(read)
    Write,       // memory(write)
}
```

Stored on `HirFunction.memory_effect`. Codegen attaches `memory(...)` LLVM attribute.

Also computes `pure: bool` (no side effects, no throw, no divergence) — used by `peephole` to gate `x == x → true` and by `inline_decision`.

## `analyses/termination.rs`

Computes whether the function **terminates**:
- No infinite loop without `break`
- No detected infinite recursion

Stored on `HirFunction.terminates: TerminationProof`. Codegen attaches `willreturn` + `mustprogress`.

LLVM uses this to hoist calls to fns proven terminating out of loops (otherwise it could introduce UB if the fn didn't terminate).

## See also

- [`tail-call-inline.md`](tail-call-inline.md) — inline_decision consumes purity
- [`shape.md`](shape.md) — other analyses
- [`../../codegen/optimization/attrs-fn.md`](../../codegen/optimization/attrs-fn.md) — attr emission

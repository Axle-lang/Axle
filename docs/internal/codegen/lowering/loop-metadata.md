# Loop metadata — `!llvm.loop` from a sema directive

**What.** How a loop's unroll and vectorisation directive becomes an `!llvm.loop` property node on its back-edge.

**Why.** The decision to unroll or vectorise is a fact about the program: a user annotation, or a heuristic over trip count and access shape. Sema makes that decision and stamps it. Codegen only states it to LLVM, on the one branch LLVM reads.

**How.** `HirLoopMeta::unroll_directive` carries a `LoopUnrollDirective`. `loops/lowerers.rs::vectorize_hint_from_directive` maps it to a `VectorizeHint`. `loops/metadata.rs::attach_loop_metadata` writes the property node at the latch.

## In the code

Files are under `crates/3-codegen/axle_codegen_lowering/src/`.

| Step | File | Entry point |
|---|---|---|
| Map the directive | `loops/lowerers.rs` | `vectorize_hint_from_directive` |
| Attach `!llvm.loop` to the latch | `loops/metadata.rs` | `attach_loop_metadata` |
| Latch of `while` / `do` / `for` | `loops/builder.rs` | `HirLoopBuilder::build` |
| Latch of a range loop | `loops/range/latch.rs` | `emit_latch` |

## From directive to hint

| `LoopUnrollDirective` | `VectorizeHint` | Source |
|---|---|---|
| `Inherit` | none | no annotation, no heuristic. The loop gets LLVM's default |
| `Source(h)` | `h` | `@vectorize`, `@vectorize(disable)`, `@vectorize(width: N)`, `@unroll(N)` |
| `Boost(n)` | `Unroll(n)` | a heuristic raised the random-access unroll factor |
| `Disable` | `UnrollDisable` | sema: a small `0..K` range over a heavy inner loop, kept from being unrolled (`decide_for_with_induction`) |
| `NoVectorize` | `Disable` | a heuristic declined to vectorise |

`Inherit` carries no `unroll.count`. The raised factor is withheld by sema from
large or call-holding bodies, so code size is decided there, not at the latch.

The heuristics are `hir_analyses::loops::loop_unroll`: a small trip count inside
a nest, a non-affine indexed read, and a strided scatter.

## Property nodes

`attach_loop_metadata` builds one distinct self-referential `!llvm.loop` node with
the property list below, and stamps it on the back-edge branch.

| `VectorizeHint` | Properties on the node |
|---|---|
| `Enable` | `llvm.loop.vectorize.enable = true` |
| `Disable` | `llvm.loop.vectorize.enable = false`, and `llvm.loop.unroll.followup_remainder` carrying that same property |
| `Width(n)` | `llvm.loop.vectorize.enable = true` and `llvm.loop.vectorize.width = n` |
| `Unroll(n)` | `llvm.loop.unroll.count = n` |
| `UnrollDisable` | `llvm.loop.unroll.disable` (a tag, no value) |

For `Width(8)` the node reads:

```llvm
br label %header, !llvm.loop !0
!0 = distinct !{!0, !1, !2}
!1 = !{!"llvm.loop.vectorize.enable", i1 true}
!2 = !{!"llvm.loop.vectorize.width", i32 8}
```

`Width(n)` pins both `enable` and the lane count. Without `enable`, LLVM's cost
model may leave vectorisation off and discard the width.

## Why `Disable` repeats itself for the remainder

Runtime unrolling leaves the iterations that do not fill a whole unrolled body in a fresh loop. LLVM gives that loop a new loop id holding only `unroll.disable`, so the `vectorize.enable = false` of the original does not follow. The `-O3` pipeline ends with a second `loop-vectorize`, which then vectorises that remainder.

A loop kept scalar (`short_trip`, `@vectorize(disable)`) would come out with a vector epilogue. `followup_remainder` carries the property to the remainder loop.

## Where it goes

The property goes on the latch: the branch that closes the iteration.

- If the loop has a dedicated update block, the update block's branch is the latch.
- Otherwise the back-edge emitted by `emit_body_and_latch` is the latch.
- A loop whose body terminated itself has no back-edge, and gets no property.

Attaching to any other terminator is silently honoured by LLVM and has no effect.

```text
LoopUnrollDirective ──► vectorize_hint_from_directive ──► VectorizeHint
                                                             │
   sema stamp (HirLoopMeta)                                  ▼
                                    attach_loop_metadata(latch_br, hint)
                                                             │
                                                             ▼
                                     latch: br label %header, !llvm.loop !N
```

## Which loops do not carry it

The walks codegen writes for itself (an array free, a join's result narrowing, a
fill) open a `CountedLoop` region and take no `!llvm.loop` property. Only the
user loops built by `HirLoopBuilder` and `for_of_range` receive one.

Guard: `crates/3-codegen/axle_codegen_lowering/src/loops/tests.rs` and `crates/6-tools/axle_cli/tests/integration/short_trip_vectorize_ir.rs`.

## Reading the code

| Question | Where |
|---|---|
| Which hint does a directive map to? | `loops/lowerers.rs`, `vectorize_hint_from_directive` |
| Which property goes on the node? | `loops/metadata.rs`, `attach_loop_metadata` |
| The remainder property | `loops/metadata.rs`, `remainder_property`; the key is `axle_common::abi::loop_hints::UNROLL_FOLLOWUP_REMAINDER` |
| The hint's definition | `axle_common::vectorize::VectorizeHint` |
| Source spelling | `crates/1-frontend/axle_parser/src/statements/mod.rs`, `parse_loop_annotation` |

## See also

- [`loops.md`](loops.md) — the loop shapes and the blocks the latch belongs to
- [`bulk-idioms.md`](bulk-idioms.md) — the loops that are replaced rather than annotated
- [`../../sema/analyses/lowering-stamps/loops-and-calls.md`](../../sema/analyses/lowering-stamps/loops-and-calls.md#loop_unroll) — the `loop_unroll` stamp
- [`../optimization/metadata.md`](../optimization/metadata.md) — the metadata catalogue

## Limits / Uncabled

| item | state | where it would plug in |
|---|---|---|
| `Inherit` loops carry no `!llvm.loop` property | by design: the directive is absent, so the loop gets LLVM's default | the `loop_unroll` heuristics in `hir_analyses::loops::loop_unroll` decide the directive; codegen does not change |
| Compiler-written walks take no `!llvm.loop` property | the walks open a `CountedLoop`, which has no hint slot | a `VectorizeHint` on the kernel's `CountedLoop` latch, if a compiler-written walk ever needs one |

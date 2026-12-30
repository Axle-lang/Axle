# The IR kernel — `cg.ir()`

**What.** The HIR-agnostic IR-assembly carrier every lowerer emits through,
`axle_codegen_llvm_kernel::ir::FnBuilder`, and the doors around it: the emission
guard, the two-phase φ, element addresses, entry-block slots, and the
control-flow regions.

**Why.** Some invalid IR still links: an instruction appended after a
terminator, a φ with no incoming edge, an `inbounds` GEP with no bound. LLVM
reports those only at `module.verify()`, far from the site that built them. The
kernel refuses each shape at the door that would emit it, as a typed
`IrError::Shape { invariant, detail }`, in every build profile.

**How.** A lowerer acquires `cg.ir()` for a burst of plumbing (`let fb = cg.ir();`)
and re-acquires it after any `&mut cg` step. The LLVM kernel never reads the HIR:
deciding *what* to emit stays in `axle_codegen`.

```
lowerer ── cg.ir() ──▶ FnBuilder ─┬─ emit / emit_named / emit_at ──▶ require_open_block ──▶ LLVM
                                  ├─ phi_seal ──▶ PhiSeal::seal     (≥1 incoming, one type)
                                  ├─ element_addr(ElemGep, IndexProof)
                                  │      Bounded(InBounds) ──▶ getelementptr inbounds
                                  │      Unbounded{because} ──▶ element_gep_unchecked
                                  ├─ slot_in_entry ──▶ alloca in the entry block
                                  └─ regions::{CondBranch, CondGuard, …} ──▶ sealed merge
```

`ProgramCodegen::ir()` (`axle_codegen_lowering/src/ctx/llvm_helpers.rs`) is the one way in.

## Three carriers, and why they are three

`ProgramCodegen` hands out three, each answering a question the other two
cannot, so a site reaches for the one whose preconditions it actually meets:

| Door | Carrier | Precondition |
|---|---|---|
| `cg.ir()` | `ir::FnBuilder` | a positioned builder — it *emits* |
| `cg.md()` | `annotate::MdBuilder` | none: a metadata stamp annotates an instruction that already exists, and several stampers run where no block is open at all |
| `cg.types()` | `types::Types` | none: a width, a struct shape, a signature being declared — the same family a lowerer names, so the two cannot answer differently |

`cg.md()` is not a thinner `cg.ir()`. Demanding a positioned builder for a
stamp is what sends a caller looking for a context it does not have, and the
`!tbaa` / `!range` / `!noundef` / `!align` stampers, `branch_weights::attach`
and the TBAA tree are all in that position.

`IrError` maps back to `CodegenError` through one `From` impl
(structural violations render via `error::msg::ir_shape_violation`).
Three gates pin the boundary: `axle_internal_lint`'s `raw-builder-in-codegen`
(no raw `cg.mcg.builder` use outside `ctx/llvm_helpers.rs`, which hands the raw
builder onward to build the guarded `FnBuilder`), `axle_internal_lint`'s
`alloca-outside-entry` rule (no `.alloca(` outside `alloc/stack.rs`), and
`axle_internal_lint`'s `panicking-downcast` (no panicking `into_*_value()` /
`into_*_type()` in production).

## The emission guard

Anything written at the end of a block passes `require_open_block`. The hazard is
writing *after* a terminator, not only writing a second one: an ordinary `add`
appended past a `ret` is equally invalid IR that equally still links.

The guard rides the three emission doors (`emit`, `emit_named`, `emit_at`), so a
door reaches it by crossing to LLVM at all. `emit_named` is what lets the
terminators — `br` / `cond_br` / `ret` / `switch` / `unreachable` — and the two
`gep`s name themselves in the refusal instead of answering for a family. A
carrier positioned *inside* a block (`with_position_before`, and the hoist at a
block's top) is exempt: writing before an instruction is sound however the block
ends, which is what makes the entry-block alloca hoist legal at all.

## φ-nodes

`phi(ty, incomings, label)` rejects an empty incoming set and any incoming whose
type differs from `ty`. The two-phase case — incomings added after the back-edge
exists — goes through the `PhiSeal` type-state: `phi_seal(ty, label)` →
`add_incoming(…)` (chainable) → `seal()`, which enforces non-empty and
type-consistent at the seal point. That shape is the only reason to reach for
`phi_seal`: the loop-header φ in `loops/range/lower.rs` is codegen's `phi_seal`
site, because its back-edge incoming does not exist when the φ is created. A
2-way merge whose blocks codegen would otherwise append itself is a **region**.

## Regions

`axle_codegen_llvm_kernel::regions` holds the shapes a back end would otherwise
assemble out of `append` and `cond_br`: open it, fill the arms, close it. Each is
`#[must_use]`, so a region left open is a compile error rather than a block
without a terminator.

| Region | Shape | Who takes it |
|---|---|---|
| `CondBranch` → `CondBranchElse` | the two-armed diamond: `open(ir, cond, CondBranchLabels)`, fill the `then` arm, `otherwise(ir, value)`, fill the `else` arm, then `seal(ir, ty, value, label)` for a value or `close(ir)` for none | `expr/control.rs`, `stmt/if_stmt.rs`, `alloc/{arena_alloc,arena_inline,transitions}.rs`, `concurrency/{await_op,launch/thunk}.rs`, `ops/magic_div.rs` |
| `CondGuard` | the one-armed region — work on the true edge, nothing on the false one, and no empty `else` block to pay for | `alloc/refcount/dec.rs`, `expr/{control,logic}.rs`, `stmt/if_stmt.rs`, `loops/precheck.rs`, `mem/prefetch.rs`, `ops/cmp/strings.rs`, `concurrency/launch/discard.rs` |
| `GuardChain` | a chain of tests: a failure falls to the next test's block, only the last reaches `miss`, every hit shares one block, and one φ folds the answer | `expr/match_pattern.rs` (the or-pattern, whose later sub-patterns must not run after an earlier match) |
| `NullGuard` | a one-armed region whose condition is "this pointer is non-null" | `alloc/{free,array_free}.rs`, `alloc/refcount/{inc,dec}.rs`, `mem/{field,reclaim_slot}.rs`, `ops/atomic.rs`, `concurrency/launch/discard.rs`, `alloc/trait_drop.rs` |
| `CountedLoop` | header / body / latch / exit around an induction variable, over a caller-supplied entry slot | `aggregates/array/{concat,fill}.rs`, `alloc/array_free.rs`, `concurrency/join/narrow.rs` |
| `LoopSkeleton` | the header / body / optional update / exit blocks of a source loop, appended in source order with no edge wired | `loops/emit.rs` (`open_blocks`), `loops/range/blocks.rs` (`open_range_blocks`) |
| `TagSwitch` | the n-way branch on a tag | `expr/trait_dispatch.rs` (the vtable dispatch), `stmt/drop_enum.rs` (the per-variant teardown), `alloc/trait_drop.rs`, `exceptions/exit_release.rs` |
| `TagRoutes` | the n-way branch on a tag to blocks the caller already holds, the first route filed for a tag winning | `exceptions/dispatch.rs` (the class a `catch` clause accepts) |
| `FastPath` | a hot arm with one named fallback every guard routes to | `builtins/string_clone.rs` — three preconditions, one shared slow call |
| `SynthFn` | a function the compiler invents, with a region to open inside it | `concurrency/launch/thunk.rs` (the spawn thunk), `concurrency/join/resume.rs` (the join state machine), `expr/fn_value.rs` (a closure's code pointer), `alloc/arena_ops.rs` (the arena-handoff operations), `concurrency/frame/array_drop.rs`, `concurrency/launch/handed_release.rs`, `concurrency/launch/refused_launch.rs`; each opens under `emit_under_fresh_state` |

Every one of them ends at the LLVM kernel's internal 2-way φ seal, which decides on
**which arms reached the merge**. It covers all four live/dead shapes. Every
2-way join in codegen rides one: the if-expression / ternary / null-coalesce
diamonds, `&&` / `||` short-circuit, the arena fast/slow merge, `unshare`'s
recovered/contended join, the await timeout merge, the spawn thunk's boxed/throw
join, the nullable string-equality join. A hand-written merge φ is how the
both-dead shape gets forgotten site by site; the `raw-cond-br-outside-region`
lint is what keeps one from being written.

| `then` branch | `els` branch | Emitted merge |
|---|---|---|
| live | live, same SSA value as `then` | the shared value, no φ |
| live | live, different value | 2-incoming `phi` |
| live | dead (terminated) | 1-incoming `phi` (the live value) |
| dead | live | 1-incoming `phi` (the live value) |
| dead | dead | `unreachable` + a zero of `ty` |

## Element addresses

`element_addr(shape, ptr, idx, proof, label)` (`builder/mem/gep.rs`) answers an
`Addr`: the address *and* the element type it was computed through, so a load or
a store at it cannot ask for a width the addressing did not use.

- `ElemGep::{Inline, Flat}` binds the index count to the pointee type, which
  makes the `[0, i]`-on-a-scalar and `[i]`-on-an-array mismatch unrepresentable.
- `IndexProof::Bounded(InBounds)` carries the evidence the `inbounds` claim rests
  on: a guard's own output, a constant discharged against a constant length, or a
  named `InBounds::assume_static`.
- `IndexProof::Unbounded { because }` routes to `element_gep_unchecked`, the GEP
  that makes no claim and says why.

A site with no bound is a site whose bounds fact is missing, not one that spells
its GEP differently. The byte-granular steps `header_slot` and `byte_addr` carry
the same in-allocation obligation as `byte_gep`; `mem::ObjectHeaders` sits above
`header_slot`.

## Slots

`slot_in_entry` (over `alloca_in_entry`) is the LLVM kernel's entry-block door for an
alloca. Codegen reaches it through the one canonical wrapper
`ProgramCodegen::entry_slot` (`alloc/stack.rs`): every stack slot lands in the
entry block, where `mem2reg` can promote it. Each slot answers an `Addr` carrying
the type it was allocated at, so a later read cannot pick its own width. The
wrapper also registers `llvm.lifetime.start` beside the alloca and the slot for
the matching `.end`, at the levels that run the IR pipeline: only stack
colouring reads the markers, and it does not run at the `-O0` floor. A caller that genuinely needs the bare pointer says `.ptr()`,
which leaves the reach for one visible at the site that wanted it.

## Aggregates and ops

- `insert_field` takes a struct and answers one, so a run of inserts building a
  fat pointer or a tagged nullable chains without a downcast between each.
- The arithmetic, bitwise, shift and cast wrappers are generic over the LLVM kernel's
  `IntOperand` / `FloatOperand`, so one wrapper serves scalar and SIMD operands
  (`int_signed_div` / `int_unsigned_div`, and the rest of the family).
- Where one machine instruction is selected by signedness, the door takes a
  `Signedness` rather than splitting in two: `int_widen`, `int_resize` and
  `int_to_float` each name the operation and take the fact.
  `int_widen` refuses a destination narrower than the value, as the three
  extend/truncate doors do, and the two operands of an `int_*`/`float_*`
  arithmetic door or a lane-wise compare must be one type, lane count included.
- The constant doors `VectorRepr::try_splat` / `try_const_lanes` and
  `StructRepr::try_const_fields` refuse a wrong lane or field type, a wrong
  count or a non-constant operand as a value. The unchecked `splat` and
  `const_fields` stay crate-private, for the kernel's own folds.
- The SIMD compares and element ops live in `builder/operators/vector.rs`, because a
  lane-wise compare answers a mask where a scalar one answers a `Cond` a branch
  may test.

## Value downcasts

`downcast::expect_int` / `expect_float` / `expect_ptr` / `expect_struct` /
`expect_vector` (`axle_codegen_llvm_kernel::downcast`) replace LLVM's panicking
narrowing. The caller states its operand-kind invariant, and a mismatch surfaces
as the named `Shape` error. `ProgramCodegen::lower_int` and `lower_ptr` fold the
common "lower this expression, read it as int or ptr" pairing.

The back end names no LLVM type: `inkwell` is absent from `axle_codegen`'s
manifest, and the `inkwell-does-not-grow` gate keeps it so. Everything the
back end needs comes out of the LLVM kernel's `ir::Context`: the module it opens, the
builder it emits through, and the `types::Types` family its type mapper reads.

## See also

- [`overview.md`](overview.md) — the three passes that drive the LLVM kernel
- [`state-carriers.md`](state-carriers.md) — the `ModuleCg` builder sitting behind `cg.ir()`
- [`dispatch.md`](dispatch.md) — the dispatchers whose lowerers call these doors
- [`../types/type-mapping.md`](../types/type-mapping.md) — the `Repr` values the doors take
- `crates/3-codegen/axle_codegen_llvm_kernel/README.md` — the LLVM kernel's own contract (R-09, `tools/watchdogs/check_l0_purity.sh`)

## Uncabled / Unwired

| Page says | Code does | Kind | Evidence |
|---|---|---|---|
| Codegen reaches `slot_in_entry` through the one canonical wrapper `ProgramCodegen::entry_slot` | `entry_slot` calls `alloca_in_entry` and builds the `Addr` itself; arena, join, handover and thunk lowerers call `slot_in_entry` directly, so those slots carry no lifetime marker | miswired | `crates/3-codegen/axle_codegen_lowering/src/alloc/stack.rs` (`entry_slot`), `crates/3-codegen/axle_codegen_lowering/src/alloc/arena_inline.rs`, `crates/3-codegen/axle_codegen_llvm_kernel/src/builder/mem/memory.rs` (`slot_in_entry`) |

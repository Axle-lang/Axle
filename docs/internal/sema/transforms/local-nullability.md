# `local_nullability` — which bindings cannot hold a null

**What.** A check-interleaved pass that stamps, on every function, whether each
parameter, each local, the returned value and each closure capture can hold a
null its type denies.

**Why.** A `Shared<T>` is non-null by type, yet `let x = cells[i]` over a
`new Shared<T>[n]` binds `x` to whatever the slot holds, a null when nothing
wrote it. A refcount operation on such a binding needs its null test; on a
proven binding the test is dropped.

Code: `crates/2-sema/axle_sema_passes/src/hir_passes/nullability/`.

## What is stamped, and who reads it

| Stamp | Written through | Read by |
|---|---|---|
| `HirLocal::nullability` | `set_nullability` | `refcount_balance`, `drop_insertion`, `load_abi_attrs` |
| `HirParameter::nullability` | `set_nullability` | the refcount nodes of a bare `Param` operand, the parameter attributes |
| `HirFunction::return_nullability` | `set_return_nullability` | the `nonnull` return attribute |
| `Capture::nullability` | `set_nullability` | the closure-capture inc and dec |

It runs after `ownership` and before `refcount_balance` and `drop_insertion`:
the inc and the dec of one binding must carry the same guard.

## Which way it errs

A binding wrongly `MaybeNull` costs a compare. A binding wrongly `NonNull` is a
refcount store through a null header. Every refusal below runs the first way.

## What a value needs

The proof is not type-based. A value is non-null when **every producer** it may
come from is, so the question is a conjunction (`value_needs.rs`).

| The value is… | It needs |
|---|---|
| a fresh allocation, a literal aggregate, `share` of an owned object | nothing |
| a local or a parameter | that binding proven |
| a cast | what its operand needs |
| a ternary, a `match`, a `??` | what every arm needs |
| a block | what its tail needs; refused without a tail |
| anything else: a call result, a field, an element, a global, `null` | refused |

A value therefore reduces to `Needs`: a list of locals and parameters, or a
refusal. One refused producer refutes the whole value.

## One reading per body

Each body is walked **once**, into a `BodyReading` (`body_reading.rs`). Every
proof is asked of that table, never of the tree again.

| Field | Holds |
|---|---|
| `locals` | each provable local with what its values need, joined |
| `calls` | each direct call, with what each argument needs |
| `returned` | what every returned value needs, joined |
| `builds_closures` | whether a capture stamp lives inside the body |

A local is **provable** when a `let` with an initialiser introduces it and
nothing gives it a value the walk cannot read:

| The body does this to the local | Effect |
|---|---|
| `let x = v`, `x = v` | `v` joins what `x` needs |
| a `let` with no initialiser | not provable |
| a compound write (`x += 1`), `&x` | not provable |
| a borrowing capture | not provable: the environment may store through it |
| a by-value capture | nothing: the copy cannot write back |

## Two proofs, one solver

Both proofs are greatest fixpoints: a rebind cycle seeded by a fresh value
stands, and a recursive call backs its own parameter as far as the outermost
call does. Both are conjunctions, so each is one system handed to the kernel's
`dataflow::conjunctive::Requirements`, solved by a single propagation from what
is refuted.

```text
 every body ──▶ BodyReading ──┬──▶ ProvenParams::of ─────────▶ proven slots
   (one walk)                 │      one system for the program:    │
                              │      slots + every provable local   │
                              │                                     ▼
                              └──▶ BodyReading::non_null_locals(params of f)
                                     one system per function        │
                                                                    ▼
                                                    FrameProof::stamp(f)
```

| Proof | Nodes | A node needs |
|---|---|---|
| interprocedural (`param_nullability.rs`) | every parameter slot, then every provable local of the program | a local: what its values need; a slot: what each call site passes it |
| per frame (`BodyReading::non_null_locals`) | the provable locals of one function | what its values need, the proven parameters taken as established |

A call site that passes no argument for a slot refutes it, and a slot the proof
is not asked about is refuted before anything is posted.

The slots are numbered by `axle_sema_facts::call::param_index::ParamIndex`, the
same `(function, parameter) ↔ node` table the other parameter fixpoints use.

## Which parameter slots are asked

The interprocedural proof reasons from the call sites this program holds, so it
is worth exactly their completeness. That question has one owner, the shared
oracle `hir_analyses::shared::enumerated_calls::EnumeratedCalls`, which every
pass proving a parameter fact from its callers reads.

| The oracle refuses | Why |
|---|---|
| any function of a build with no entry point | a library sees none of its callers |
| a function named as a value, or a closure's hoisted body | called through a value no site names |
| an overridden method, a method filling a trait slot | reached through dispatch |
| native, machine, a template, the entry point | not entered by a listable call |

`param_slots.rs` adds what this pass's own reading does not cover.

| Refused here | Why |
|---|---|
| no direct `Function` call names it | no site to prove it from |
| a method | the reading records `Function` targets only |
| exported to C | entered from outside the program |
| a carried stdlib body | its stamps are the stdlib build's |
| the parameter is written or address-taken (`HirBlock::binding_writes`) | the slot may hold a value no caller passed |
| not a strong-refcounted type | nothing reads the stamp |

A lambda's sites are covered: every lambda that compiles is hoisted into
`program.functions`, a capturing one behind its closure's function id.

## Captures

A capture of a local inherits the creating frame's proof. A captured parameter
keeps its guard, as a bare parameter operand does. The captures are the only
stamp that lives inside a body, so a body that builds no closure is not walked
a second time.

## Guards

| What | Where |
|---|---|
| each rule on real front-end programs | `crates/2-sema/axle_sema/tests/pipeline/local_nullability.rs` |
| the interprocedural proof on front-end programs, and against a round-by-round proof | `hir_passes/nullability/param_nullability_tests.rs` |
| the reading and the per-frame proof on hand-built bodies | the test modules of `body_reading.rs`, `value_needs.rs`, `local_nullability.rs` |
| the solver against the round engine, exhaustively | `axle_sema_kernel/src/dataflow/conjunctive.rs` |

Guard: `cargo test -p axle_sema_passes --lib nullability` and `cargo test -p axle_sema --test pipeline nullability`.

## See also

- [`../typing/nullable-narrowing.md`](../typing/nullable-narrowing.md) — the typed counterpart: `T | null` narrowed to `T`.
- [`../analyses/lowering-stamps/abi.md`](../analyses/lowering-stamps/abi.md) — the `nonnull` attribute the verdict becomes.

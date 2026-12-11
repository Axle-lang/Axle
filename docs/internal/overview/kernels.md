# The L0 kernels — language-agnostic mechanism

Four crates sit **below** every Axle domain type: `axle_interval`,
`axle_sema_kernel`, `axle_codegen_kernel` and `axle_codegen_llvm_kernel`. They hold the reusable *mechanism* a compiler
phase repeats — mechanism that is language-agnostic, testable apart from Axle's
semantics, and reused across analyses. The kernel owns *termination* and the
*algebra*; the **consumer** owns *soundness* (monotonicity of transfer functions,
choosing widening thresholds, mapping HIR onto the domain). This is rule **R-09**.

| Page | Covers |
|---|---|
| [`kernels/pass-scheduler.md`](kernels/pass-scheduler.md) | `Pipeline` entry invariant, declared-order execution, `try_new` validation |
| [`kernels/dataflow.md`](kernels/dataflow.md) | The fixpoint engines: `grow_fixpoint`, `propagate`, `worklist`, `nodes_on_cycle`, `iterate_to_fixpoint`, `loop_cycle::settle_loop_cycle`, `forward_dataflow_widened`, `refine_greatest_fixpoint`, `assume_verify_loop_invariants` |
| [`kernels/graph.md`](kernels/graph.md) | Control-flow graphs (`StructuredBuilder`, `BuiltCfg` and its three invariants) and the dominance oracle: `DomTree`, `DomFrontier`, `PostDomTree`, `LoopForest` |
| [`kernels/ownership.md`](kernels/ownership.md) | Exactly-once release: `Backings` (which names reach one storage), `ReleaseLedger` (that one storage carries one release, filed with its allocation's plan), `ExitFrames` (which entries each way out of a body runs), `handover` (whether every caller hands a parameter a value it owned alone) and `decide` (one release owner per site from property facts, a refusal where no rule claims it) |
| [`kernels/induction.md`](kernels/induction.md) | Induction algebra: `Poly`, `Recurrence` (`invariant + Σ stride · j`), the span a group of indices covers, and the wrap argument that makes one precheck exact |
| [`kernels/domains.md`](kernels/domains.md) | The interval lattice (`axle_interval`, range analysis), the `relational` zone domain, the `bounds` obligation oracle, proof justification via `provenance` |
| [`kernels/annotations.md`](kernels/annotations.md) | The annotation engine: `Registry` of `Spec`s (name, sites, value shape), `resolve` — one walk yielding the values a site states and the typed `Refusal`s |
| [`kernels/ir-builder.md`](kernels/ir-builder.md) | The LLVM kernel: `FnBuilder` with guarded IR construction, the `regions` that open and close a control-flow shape, `bounds` / `IndexProof`, `AbiLayout`, `attr_plan`, `abi64` |
| [`kernels/codegen-core.md`](kernels/codegen-core.md) | The back end's neutral core: the scoped caches, the dense id map, the release walk above a floor, the builtin router. No dependency, so nothing in it can name LLVM |

The split of responsibility, as a picture:

```text
  consumer (L2 / L3: axle_sema, axle_codegen)      soundness
  ├─ says what a transfer function means over HIR
  ├─ keeps every transfer monotone, picks widening thresholds
  └─ calls into the kernel
        │
        ▼
  L0 kernel (axle_sema_kernel, axle_codegen_llvm_kernel)  termination + algebra
  ├─ fixpoint loop, dominance, interval and zone algebra
  └─ guarded IR construction, no Axle type in sight
```

## Why L0 kernels

The loop, the timing, the convergence, the φ-seal guard are mechanical and
identical across analyses. Isolating them makes the mechanism reusable and —
the real payoff — **testable apart from Axle's semantics**. Each kernel module
carries its own unit tests over toy lattices / toy graphs, so a bug in the
convergence loop cannot hide behind a bug in the sema policy that rides it.

A non-monotone consumer still terminates; it merely converges to an order-dependent
result. The kernel states this contract explicitly in every interface.

## Purity boundary (R-09)

The kernels reference no Axle domain type (`HirProgram`, `HirExpr`,
`AxleType`, …), and read only the **mechanism** half of `axle_common`:
`IntKind` / `IntBits`, `strength_reduce`, `word` (a machine word's width and
byte order), `span_width` (the width a span is formed in) and `edit_distance`
(with the typo ceiling it ranks names under), plus `timed` and `Profiler`
(how long a scheduled pass took), which name no language. Its
policy half stays above them — `limits` states where a field of an Axle object
lives, `abi` names Axle's runtime symbols, `word_access` names the word
intrinsics a program calls. A kernel that reads any of them is one that a back
end for another language could not reuse. The mechanism modules import none of
the policy ones either, since a kernel inherits whatever they read.
`tools/watchdogs/check_l0_purity.sh` greps the kernels' sources and manifests
and the mechanism modules' imports; `tools/watchdogs/check_layers.sh` pins the
forbidden edges.

## See also

- [`crate-layout.md`](crate-layout.md) — the L0–L4 layers and R-09
- [`pipeline.md`](pipeline.md) — where the kernels sit in the flow
- [`../sema/analyses/value-range.md`](../sema/analyses/value-range.md) — the range analysis riding the `interval` domain
- [`../memory/ownership/flow-lattice.md`](../memory/ownership/flow-lattice.md) — the ownership flow analysis, its loop walks settling through `loop_cycle::settle_loop_cycle`
- `crates/0-base/axle_interval/README.md`, `crates/2-sema/axle_sema_kernel/README.md`, `crates/3-codegen/axle_codegen_llvm_kernel/README.md` — per-crate READMEs

## Limits / Uncabled

| Item | State | Where it would plug in |
|---|---|---|
| `axle_sema_kernel` publishes its modules directly | Its surface is only as narrow as its own `pub` items; no gate measures that. `axle_codegen_llvm_kernel` has the single-door form. | Apply the `lib.rs` namespace door of `axle_codegen_llvm_kernel` to `axle_sema_kernel`. |
| Purity of the kernels | A text scan (`check_l0_purity.sh`), so a kernel importing a policy module by an unusual spelling would slip past it. | An `axle_internal_lint` rule over the parsed imports. |
| Round-based forward solve `forward_dataflow_widened` | Kept for its one consumer; a new consumer is told to use `solve_forward`. | Migrate that caller, then retire the solver. |

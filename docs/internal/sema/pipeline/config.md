# `TransformsToggle` + `PipelineConfig`

**What.** The two structs that choose which sema transforms run, and the presets
that build them.

**Why.** Callers want different sets: the editor needs source-shaped HIR, the
command line wants full optimisation, and `-O0` wants only what correctness
depends on.

```text
  caller                       preset                          effect on the table
  ─────────────────────────    ─────────────────────────────   ────────────────────────
  build at -O1 and above    →  PipelineConfig::full()               every transform
  build at -O0             →  PipelineConfig::floor()              Lower-tier only
  LSP (editor destination) →  PipelineConfig::for_lsp()            full set minus the
                                                                    passes that move spans,
                                                                    ConstOnly lets
```

`PipelineConfig` is `pub` in `axle_sema_passes::pipeline`, with `pub(crate)` fields and presets. It is the **internal** wiring between `analyze_with_opts` and the transforms pipeline. `TransformsToggle` is `pub`, but every door on it is `pub(crate)`: its presets, its raw setters and `try_disable`, which refuses a mandatory transform.

Callers shape the pipeline through [`AnalyzeOptions`](../README.md), not by constructing a `PipelineConfig` directly.

| Caller | Entry | Result |
|---|---|---|
| Editor | `AnalyzeOptions::for_lsp(meta)` | sets `HirDestination::Editor`, `TrivialInlining::Disabled` and `EntryPoint::Optional`; the destination selects `PipelineConfig::for_lsp()` and leaves the HIR uncut by `machine_lowering` |
| CLI | `AnalyzeOptions::for_user()` / `with_stdlib(meta)` | `HirDestination::Codegen` → `PipelineConfig::full()`, or `PipelineConfig::floor()` when the level runs no optional transform |

`TrivialInlining` is an optimisation choice only: `Disabled` drops
`inline_trivial` and nothing else.

## `TransformsToggle`

One `bool` per pipeline transform. Each field is the `gate` of one row
in the `hir_passes/transforms_schedule/` tables —
`transforms_schedule::run_pre_check` / `run_post_check` skip the
disabled passes.

```rust
// crates/2-sema/axle_sema_passes/src/hir_passes/config.rs
#[derive(Debug, Clone, Default)]
pub struct TransformsToggle {
    // Phase A — scalar simplifications
    pub const_fold:      bool,
    pub peephole:        bool,   // also covers abs_idiom + array_idioms

    // Phase B — allocation & inlining
    pub escape_analyse:  bool,   // the mandatory escape stamp; pre-check, before escape_promote
    pub escape_promote:  bool,
    pub inline_trivial:  bool,
    pub ctor_inline:     bool,   // splice owned-container ctor at `new C(...)`; pre-check, before escape_promote
    pub factory_inline:  bool,   // splice a factory's returned allocation at `let x = f(…)`; pre-check, before ctor_inline

    // Phase C — elimination & restructuring
    pub dce:             bool,
    pub strength_reduce: bool,
    pub cse:             bool,   // intra-block CSE; after licm, before dce
    pub licm:            bool,   // scalar loop-invariant code motion
    pub self_tail_call:  bool,   // self-tail-recursion → while(true)

    // Phase F — final annotations
    pub slot_class:      bool,

    // Allocation peephole — drop the calloc zero-fill when the
    // following loop overwrites every element.
    pub unzeroed_alloc:    bool,

    // Auto-vectorise affine element-wise loops (SIMD main + scalar tail)
    pub auto_vectorize:  bool,

    // for-of monotonic-flag → early break rewrite
    pub monotonic_break: bool,

    // `obj?.field` → `obj.field` on a proven-non-null receiver
    pub safe_field_narrow: bool,   // post-check, after inline_trivial

    // Clamped-lookahead `Prefetch` on a loop body holding `table[index[i]]`;
    // post-check, after auto_vectorize and before strength_reduce
    pub gather_prefetch: bool,

    // A small function's heavy branch moved into `<name>$tail`, kept out of
    // line; post-check, after dce
    pub branch_outline: bool,

    // `(p as i64 + k) as ptr<T>` folded into one in-bounds byte GEP;
    // post-check, last before slot_class
    pub ptr_offset: bool,

    // How each parameter crosses the call boundary, and the place a
    // by-address one is lent; pre-check, after the five opening rows. Mandatory (`Lower`)
    pub param_passing: bool,

    // Signed `Div` / `Mod` whose divisor a literal or a bounded slot's window
    // proves `>= 1`; post-check, before licm, cse and auto_vectorize,
    // which each require it. Optional (`Optimise`)
    pub div_guard: bool,

    // A literal vector list whose lanes read one buffer, or one raw read each,
    // becomes a single gather; post-check. Optional (`Optimise`)
    pub gather_literal: bool,
    pub gather_addresses: bool,
}
```

`abs_idiom` and `array_idioms` are **not** separate toggles — they
are sibling canonicalisation passes that ride on `peephole`. There is
one `bool` per shipped pass (one per `Transform::ALL` entry).

### Adding a transform

A new transform lights up along a six-step chain, every link a compile error
until it is written:

1. The `bool` in `TransformsToggle`.
2. The variant in `axle_sema_core/src/transform.rs`.
3. Its `Transform::ALL` entry.
4. Its `tier()` arm: the verdict that decides whether the floor may drop it.
5. Its `slot()` arm in `hir_passes/config.rs`: the one place the typed vocabulary meets the field table, so `enable` / `disable` cannot disagree about which field a transform owns.
6. The row in `hir_passes/transforms_schedule/`, a `Row { label, tier, destroys, requires, gate, body }` literal (`transforms_schedule/mod.rs`). A rewrite takes `RowBody::Rewrite`, one that also reads the let-propagation inputs takes `RowBody::WithInputs`.

The `Transform` enum is typed so a caller cannot spell a transform wrong, and adding one breaks the build until it is classified. `all()` and `floor()` are both built by one `selecting()` over `Transform::ALL`, so neither lists a field.

## `PipelineConfig` presets

```rust
pub struct PipelineConfig {
    pub(crate) transforms:  TransformsToggle,
    // What the emitted code executes, threaded to `auto_vectorize`. The SIMD
    // baseline on the paths that never asked (tests, LSP).
    pub(crate) simd_capabilities: axle_common::SimdCapabilities,
    // How far `const_fold`'s local substitution reaches: `Substitute` folds a
    // provably-unwritten `let` the way it folds a declared `const` — the two
    // spellings mean the same thing and should compile to the same facts —
    // while `ConstOnly` is the editor's, where an identifier replaced by its
    // literal is one hover cannot resolve.
    pub(crate) lets: LetPropagation,
    // Who reads the result. For `Codegen`, a launch runs a native's suspend form
    // or a function's machine clone; for `Editor`, it keeps the name the source
    // wrote.
    pub(crate) destination: HirDestination,
    // The crates of a workspace build, for the `crate_symbols` row. `None`
    // when one crate is compiled alone.
    pub(crate) crate_symbols: Option<Rc<CrateSymbols>>,
}
```

The level is not stored on the config; it arrives as the one bit the config needs
from it — *do the optional transforms run* — and picks `PipelineConfig::full()` or
`PipelineConfig::floor()`, which pre-fill `transforms` with `TransformsToggle::all()`
or `TransformsToggle::floor()`. The CLI derives that bit from
`OptLevel::enables_hir_transforms()`, threaded through
`AnalyzeOptions::optional_passes` → `RunRequest`.

| Preset | Description |
|---|---|
| `PipelineConfig::full()` | Every shipped transform: each variant of `Transform`, listed in [`../transforms/overview.md`](../transforms/overview.md). `-O1` and above. |
| `PipelineConfig::floor()` | The `-O0` floor: only the transforms `Transform::tier` classifies `PassTier::Lower`. Derived from the tier, never listed, so the compiler and the two differential guards cannot disagree about what the floor is; [`overview.md`](overview.md) names them and gives each its reason. |
| `PipelineConfig::for_lsp()` | Starts from the full set then disables the passes that rewrite or remove user expressions (below), and sets `lets = LetPropagation::ConstOnly` and `destination = HirDestination::Editor`, so an unwritten `let` and a spawned function keep their names for hover. Orthogonal to the level: the editor's exclusions are about keeping source shapes, so an LSP run at the floor drops both sets. |

The floor is *not* the empty table, and the distinction is load-bearing. A transform classified `Lower` is not an optimisation too valuable to skip; it is not optional at all.

`escape_analyse` stamps the verdict `drop_insertion` reads to decide who owes a release. Without it, neither reading of a surviving `HeapAlloc` is correct, which is why the floor is defined by the tier rather than by turning everything off.

The floor is not the only way a pass can go missing. `AnalyzeOptions::with_disabled_transforms` names individual passes, which is how the introspection tooling attributes an effect to one. That door refuses a mandatory transform:

1. `TransformsToggle::try_disable` returns `MandatoryTransform`.
2. The refusal is reported as an internal diagnostic rather than granted.
3. So the `analyses_run` bit `escape_analysis` is one no configuration can leave false.

That is what lets `drop_insertion` trust that every allocation carries a verdict, and what lets `assert_analyses_ran` hold it.

| Request | Answer |
|---|---|
| `-O0` | the `Lower` transforms run; the rest are dropped |
| `without: ["licm"]` | granted — `licm` is `Optimise` |
| `without: ["escape_analyse"]` | refused: no allocation would carry a verdict, and neither reading of a bare `HeapAlloc` is correct |
| `without: ["escape_promote"]` | refused — for its **position**, not its output: it rewrites the shape the verifiers after it read, so an optional pass there would make a diagnostic depend on the level |

## Why LSP disables some passes

The LSP needs to see expressions **as the user wrote them** for hover,
signature-help and goto-def. Transforms that rewrite or remove user expressions
break the `HirNodeId` → source-span mapping.

So `for_lsp()` turns off the sixteen transforms of its `SPAN_REWRITING` list
(`hir_passes/config.rs`):

| Transform | Why the LSP turns it off |
|---|---|
| `ctor_inline` | splices a constructor body into the caller at the `new C(...)` site; the original allocation shape vanishes from the index |
| `factory_inline` | replaces `f(args)` with the allocation `f` returns; hover on the call would find a `new T(...)` the user never wrote at that position |
| `inline_trivial` | substitutes the callee's body; the original `Call` shape vanishes from the index |
| `dce` | removes unused bindings |
| `peephole` | rewrites expression shapes (`a + 0` → `a`, etc.) |
| `strength_reduce` | rewrites operators (`x * 2` → `x << 1`) |
| `self_tail_call` (TRE) | rewrites the body into a `while(true)` and replaces parameter reads with shadow locals |
| `licm` | moves a `let` out of the loop body, losing its source position |
| `cse` | rewrites repeated subexpressions into synthesised temporaries |
| `auto_vectorize` | rewrites the loop into a SIMD main loop + scalar tail |
| `safe_field_narrow` | rewrites a `SafeField` access node into a plain `Field`; the LSP wants the source-shaped `?.` for hover and semantic tokens |
| `gather_prefetch` | prepends a statement built out of copies of the table, the index array and the affine index, each carrying the original's span at a position the user never wrote; an editor never codegens, so the hint buys it nothing to offset that |
| `branch_outline` | moves user statements into a synthesised `<name>$tail`; hover on them would resolve inside a body the user never wrote |
| `ptr_offset` | replaces the `(p as i64 + k) as ptr<T>` cast nodes the user wrote with an `AddrOf(Index …)` the span index never saw |
| `gather_literal` | replaces the literal vector list the user wrote with a `Gather` call at the same position |
| `gather_addresses` | does the same with a `GatherAddresses` call, over the addresses its raw-read lanes named |

Beside these, `for_lsp()` also sets `lets = LetPropagation::ConstOnly`. A `let` bound to a literal then keeps its identifier in the HIR rather than being replaced by the value. This is the same reason as the rows above, applied to a fold that has no toggle row of its own.

## See also

- [`overview.md`](overview.md) — full pipeline
- [`../transforms/overview.md`](../transforms/overview.md) — each transform detail
- [`../../lsp/README.md`](../../lsp/README.md) — LSP-side architecture and the preset the server analyses with
- `crates/6-tools/axle_lsp/README.md` — module map

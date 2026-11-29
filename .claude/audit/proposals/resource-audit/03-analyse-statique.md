# 03 — Static analysis: byte and work ranges, per site, per function, per call

> Last review: 2026-11-29

> What is asked: « at least the range for each thing, with mathematical variables for the dynamic things ». It is a **resource** analysis (upper and lower bound of a cost as a function of the inputs), a known class of static analysis. The contribution here is not the algorithm: it is that **Axle already has three quarters of the material**, stamped and tested.

## 1. What is reused

| Need | Existing piece |
|---|---|
| tier of each allocation | `alloc_routing` (`StackAlloc` / `HeapAlloc` / `SharedAlloc` / `ArenaAlloc` / `NewArray` / `ArrayRepeat` + `strategy`) |
| who releases, when | `escape_analyse`, `drop_insertion`, the release ledger of the kernel; `axle_own` already draws from it the list of unreleased bindings |
| constant element count | `buf_count`, `len_source`, `field_len` |
| polynomials over opaque keys | `axle_sema_kernel::induction::Poly<K>` — addition, subtraction, product, bounded in terms, degree and coefficients |
| affine forms of a loop's indices | `Recurrence<K>` and the canonicaliser `axle_hir_facts::loops::canon` |
| relations `i < n ≤ size` | the relational analysis (bounded differences), its interprocedural entry facts |
| value intervals | `value_range` (the kernel's interval domain) |
| call graph and cycles | `hir_analyses/shared/call_graph.rs` (`recursive_functions`, which delegates to `nodes_on_cycle`) |
| termination | `effects/termination` (a fixpoint on the call graph) |
| a refusal that says what to do | `axle_hir::decision::Blocker` + `what_would_unblock` |
| sizes in bytes | `AbiLayout::abi_size` (codegen kernel) |

What is **missing**: the assembly. Today `HirTripCount` states only a **literal** upper bound (« the loop runs at most 3 times »), or the ceiling a bounded slot's window gives (`for x of 0..d` with `d : i32<0..9>`, in `hir_analyses/loops/trip_count.rs`), because its only reader is a branch weight; a loop `0..n` with an unbounded `n` stays `Unknown`. The **symbolic** bound is needed.

## 2. The domain

```text
Sym      = Param(i) | Len(Param(i)) | Size(Param(i))   -- canonical interface keys, already in place
         | Input(k)                                     -- a value read from outside (args, stdin, file)
         | Trip(loop)                                   -- the number of iterations of a non-affine loop
         | Depth(fn)                                    -- the depth of a recursion
Bound    = Poly<Sym>  |  Unknown(CostBlocker)
Range    = { lo: Bound, hi: Bound }
```

A quantity is one of: `exact(v)` (lo = hi, constant), `range(lo, hi)` (constants), `poly(lo, hi)` (symbolic), `unknown(reason)`.

- A **polynomial** covers `w·h`, `2·n + 16`, `n²`. A cost in `n log n`, `2ⁿ` or `n / k` is not a polynomial: it becomes `Unknown(NonPolynomial)`, **never** a silent approximation.
- The symbols are **those of the relational analysis** (κ0, parameters, `Len`, `ContainerSize`), at fixed positions: a summary survives the key table that produced it. It is a single infrastructure with §X25.
- `Max(a, b)` is not a polynomial. The analysis keeps a list of at most four candidates; beyond that it takes the high envelope and marks the bound `loose`.
- A non-affine trend loop (`i *= 2`) gives `Trip(loop)` with the relation `Trip ≤ ⌈log₂ n⌉ + 1` if the form is recognised, otherwise `Unknown(NonAffineTripCount)`.

### The reasons for not knowing (`CostBlocker`)

Same vocabulary and same discipline as the refusals of `axle_why`. Each has its sentence `what_would_unblock()`:

| Reason | What lifts it |
|---|---|
| `NonAffineTripCount(loop)` | a guard `i < 1000`, or a loop rewritten in affine form |
| `RecursionWithoutMeasure(fn)` | a parameter that decreases (`n - 1`) towards a tested base case |
| `IndirectCall(site)` | a direct call, or a program where the class of the target is unique |
| `NativeUndeclared(fn)` | a line in the stdlib cost file for this native |
| `ForeignCall(fn)` | nothing: a foreign function is not counted, the report says "out of reach" |
| `UnboundedInput(sym)` | an `assume` on this symbol, or a guard that bounds it |
| `NonPolynomial(expr)` | a reframing of the count computation in affine form |
| `ClosureUnknown(site)` | a call to the known lambda |

## 3. The transfer rules

A structured walk of the HIR after `drop_insertion`, which computes for a block the quadruple `(allocated, transient peak, retained at exit, work)`.

| Construction | Effect |
|---|---|
| allocation of a site | `allocated += n × sizeof(T) + header(tier)`; lifetime read from `drop_insertion`: `Frame` (released at exit), `Iteration` (released at each turn), `Escapes(to)` (returned, stored), `Retained` (owner without release: conservative leak) |
| sequence | `retained` adds up; `peak = max(peak, retained_before + peak_of_the_instruction)` |
| `if` | envelope: `lo = min`, `hi = max` of the arms; an arm that `throw`s does not contribute to `retained` |
| loop of `k` turns (symbolic) | `allocated × k`; `retained × k`; `peak = (k−1) × retained_per_turn + peak_of_the_body` |
| direct call | the summary of the callee, its parameters replaced by the affine expressions of the arguments |
| recursive call | `Depth(fn)` if a decreasing measure is recognised (the parameter decreases by a constant towards a base case); otherwise `Unknown(RecursionWithoutMeasure)` |
| indirect / trait / lambda call | union of the targets **only** if the program is closed and the target table known (same door as `SealedCallees`), otherwise `Unknown` |
| `spawn` / `await` | the allocation of the callee counts at the place of the `spawn`; the concurrent peak is the **sum** of the live tasks (high bound) |
| `throw` / `catch` | the throw path releases what the unwinding records release; the envelope of the `if` covers "before the throw" |
| foreign call | not counted, marked |
| `defer` | release added at scope exit |

### The bounds of the range, and what they mean

For the **memory retained at exit**:

- `lo` = what is **proved** retained (a result that escapes, an owned field);
- `hi` = `lo` + everything the ownership analysis **refused to prove released** (the conservative leak, which `axle_own unreleased` already lists).

The width of the range is therefore the measure of what the ownership proofs cost, and it is a useful result in itself: « this body retains between 0 and 8·n bytes; the difference is the binding `tmp` at line 31, unreleased for lack of a proof ».

For the **total allocated** and the **peak**, the low bound is what **Axle emits**. LLVM can remove an allocation / release pair at `-O2`, so a measure on an optimised binary may fall under this bound; the oracle of [05](05-entrees-et-oracle.md) compares at `-O0`.

## 4. The bytes: where `sizeof` is decided

`Poly` counts **elements**; the byte is a product by `sizeof(T)`. The plan adds **no** size computation on the sema side: the page on the field layout forbids it explicitly (« a `sizeof` that would diverge from the emitted structure is the most expensive bug this compiler can produce »). The stamped fact is `(element type, count)`; the resolution into bytes is done at read time, through `AbiLayout::abi_size`.

- **Today** `layout_query::size_of` is a private function of codegen. A public door is needed: `Compiler::type_sizes(&HirProgram) -> TypeSizes`, which returns the sizes and alignments of the target. `axle_mcp` links `axle_codegen` and calls it; a reader that does not link codegen (the LSP does not necessarily depend on it: to confirm) displays `n × T` without the byte.
- The runtime constants that the range consumes (size of an arena chunk, header of `Shared`, default stack size) live today **in** `axle_runtime`. They move into `axle_common::limits` (CONV-007), read by the runtime and by the analysis.

### Table of tiers (what the range adds to `n × sizeof(T)`)

| Tier | Bytes requested | Residence added | Counted as |
|---|---|---|---|
| stack (`alloca`) | `n × sizeof` | none | **frame**: adds up along the call chain, not the heap |
| arena | `n × sizeof` rounded to the alignment | `⌈bytes / 64 KiB⌉` chunks; the released ones stay in the free-list (≤ 8) | heap |
| heap (`malloc`) | `n × sizeof` | the allocator adds a remainder the program does not know: `+ε`, named | heap |
| huge (≥ threshold) | `n × sizeof` | rounded to the huge page | heap |
| `Shared<T>` | 16 + `sizeof(T)`, rounded to the 16 B class | the cache keeps the freed blocks (classes ≤ 1024) | heap |
| coroutine frame | size of the frame structure, per live `async` call | pool by exact size | heap |
| task stack | — | 1 MiB reserved, committed on demand | headroom |

The **headroom** is a separate result: `1 MiB − deepest call chain` (the sum of the frames on the most costly path of the call graph, `Depth(fn)` for a recursion).

## 5. The stdlib containers

An `ArrayList.add` has no simple polynomial cost: the capacity doubles.

- `ArrayList` doubles its capacity (`__growTo(cap * 2)`); the relational analysis already recognises this form to prove `size ≤ cap`. It serves as a **seed** for a geometric-recurrence recognition.
- After `n` additions, the capacity `c` satisfies `n ≤ c < 2n` (for `n` beyond the initial capacity), hence **stable** bytes in `[n·s, 2n·s)` and a **transient** peak at each growth of `c_old + c_new ≤ 3n·s` (the old buffer and the new one coexist during the copy; for a buffer of the huge tier, `realloc` is allocate-copy-free).
- These two envelopes are **affine**: the range is expressed in `Poly` without any `log` function. Two columns, therefore, for a container: `stable` and `transient`.

Where do the summaries of the stdlib methods live?

1. **`.axle` bodies**: the same analysis runs over the HIR of the stdlib, and the summary is **carried by the metadata blob** (`stdlib_meta.bin`) — it is a bump of `CURRENT_SCHEMA_VERSION`, an entry in `METADATA_VERSIONS.md` and a new `PINNED_SCHEMA_VERSION`, because the blob is positional bincode.
2. **Rust natives** (`is_native`, without body): a **cost file** of data, per module, that `build.rs` validates against `native_scan` (each native has a line, or an explicit `opaque` line). No new language annotation: the annotation belongs to the `axle_attr` engine, never taken. A native without a line gives `NativeUndeclared`.

## 6. Work (static CPU)

The same walk, a second quantity: the **work** `W`, in abstract units.

| Event | Weight (model constant) |
|---|---|
| arithmetic operation, comparison, load, store | 1 |
| bounds guard kept | 1 + a separate `bounds_traps` counter |
| exception probe kept | 1 + a separate counter |
| call | fixed overhead + summary of the callee |
| allocation | depending on the tier: stack < arena < heap < huge; `Shared` adds an atomic |
| refcount increment / decrement | weight of an atomic |

The weights are **constants of the model** (a module `axle_common::cost_model`, each documented by what it measures), never figures measured in a comment (CONV-038). They are **calibrated**, not fixed: `axle bench` provides a `ns / unit` per machine, stored outside the source tree. The report always gives `W` first (exact, `static_fact`) and an estimated time afterwards (`empirical_estimate`).

## 7. Where it lives in the pipeline

- **Sema**, `hir_analyses/cost/`: an **optional** family of passes (`PassTier::Optimise`: no mandatory reader, hence safe to omit), activated by `AnalyzeOptions`, **not** by default in `axle build`. It `requires` `alloc_routing`, the length analyses, the relational analysis and the call graph, and runs **after** `drop_insertion`.
- Writing: a single writer, through a named setter (CONV-040), on `HirProgram`. The storage is **per function** (`FunctionId` → `FunctionCost { sites, summary }`), with the `HirNodeId` of the site as **data** and not as a key: tables indexed by `HirNodeId` have already cost two miscompiles, when an id was 0 or a node had been re-materialised.
- **Journal**: each `unknown` is a `Decision` of subject `ResourceBound`, with its `CostBlocker` — so `axle_why not:cost` answers without new code.
- No reader in codegen. The readers are the MCP (`axle_cost`), the LSP (hover: the "one site, one tier, no range" slice of the tier hover plan, already ready), and the CLI.
- **LSP compatibility.** The LSP runs with `inline_trivial` and other passes **switched off** (`for_lsp()`). For the cost, this is an advantage: the function boundaries are intact.

## 8. Closed by default, like the interprocedural analysis

The doors of the interprocedural relational analysis are the right discipline: a summary is concluded only for a **sealed** callee (all its callers known, first-order program, no lambda hides it). The cost analysis copies this rule: on a call whose set of targets it cannot close, it says `unknown(IndirectCall)` and never assumes « zero ».

## 9. Example (illustrative values)

```text
axle_cost fn:buildGrid  assume w∈[1,4096] h∈[1,4096]                   verdict: pass  (1 inconnue)
SITE  LIGNE  TIER   FORME        COUNT   OCTETS                          VIE
 a1    L3    heap   i64[]+hdr    w·h     8·w·h+16  ∈ [24, 134 217 744]   retenu → rendu (l'appelant possède)
 a2    L6    stack  i32[]        w       4·w       ∈ [4, 16 384]         cadre, chaque tour de y
 a3    L9    heap   Cell         h·w     24·h·w    ∈ [24, 402 653 184]   RETENU CONSERVATEUR — preuve refusée
                                                                          (E: sorti par un champ — axle_why not:release)
TOTAL alloué     : [ 48 , 536 870 976 ]
      pic        : [ 24 ,   4 194 328+ ]   transitoire: a2 une fois
      retenu rendu: [ 24 , 536 870 960 ]   dont fuite possible: [0, 402 653 184] (a3)
      pile (cadre): [ 8 , 16 392 ]         headroom tâche: ≥ 1 032 184
      travail     : 6·w·h + 3·h + 11       (static_fact ; unités du modèle)
```

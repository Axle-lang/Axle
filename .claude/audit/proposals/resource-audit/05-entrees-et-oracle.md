# 05 — Running a body on generated inputs, and the oracle that links the two sources

> Last review: 2026-11-29

## 1. Analysing a **body**, not only a program

Two distinct needs, two mechanisms:

| Need | Mechanism | Requires |
|---|---|---|
| "what does `f(n)` cost for every `n`?" | `axle_cost` (static) on `fn:f` | a program that passes sema; `EntryPoint::Optional` dispenses with `main` |
| "what does `f(x)` cost for these `x`?" | `axle_profile entry:f` (dynamic) | an **executable entry point** |

The second runs into a convention: the entry point is recognised **by its name** (`is_program_entry`, read in one place only), and `main_present` requires a free `main` that is not native. An isolated function is therefore not runnable as it stands.

**Solution: a generated harness.** The tool builds a unit = the user's source **without `main`** + a generated `main` function, in `.axle` text, which builds the inputs and calls `entry`. The harness goes through the existing `inline` path: it is type-checked by the compiler, so a badly generated input is a diagnostic, not a crash.

```text
// generated — the value of n arrives through argv, one run per size
fn main() : i32 {
    let n = argInt(0);
    let a = genArray<i64>(n, Pattern.Reverse);   // builds an input of n elements
    entry(a);                                    // the measured call
    return 0;
}
```

If the source already contains a `main`, the tool refuses with the instruction (`E_ENTRY_CONFLICT`: "remove or rename `main`, or pass `entry`"). Composing at the AST level (removing `main` from a `Program`, adding the harness to it) is the clean form; it requires a door the pipeline does not expose today. **Open decision** (06).

## 2. Generators, driven by types

The parameter types are in the HIR. One generator per type, with **patterns** that trigger different worst cases:

| Type | Sizes | Patterns |
|---|---|---|
| integer | `0, 1, 2, −1, MAX, MIN, 2ᵏ, 2ᵏ±1` | — |
| boolean | `false, true` | — |
| `T[]` (array) | scale `0,1,2,4,…,2ᵏ` | zeros, constant, increasing, decreasing, alternating, seeded random, all equal except one |
| `string` | scale of lengths | empty, ASCII, repeated, multi-byte UTF-8 |
| class / struct | built by its constructor with generated arguments | — |
| collection (`ArrayList<T>`, `HashMap<K,V>`) | scale of sizes | distinct keys, **colliding keys**, increasing / decreasing insertion order |
| `Shared<T>` | a graph of `k` nodes | chain, star, cycle (for §486) |

The **escape hatch**: `gen: { "xs": "buildMyInput(n)" }`, an Axle expression that is simply inserted into the harness. It serves everything the generator does not know how to build, and it stays type-checked by the compiler.

The **existing byte fuzzer** (`axle_fuzz`) is another tool: it looks for crashes. This one looks for **costs**, and its inputs are typed, not bytes.

## 3. The size sweep

- **Scale**: `0, 1, 2, 4, 8, …` up to `to`, bounded by the ceilings; `steps` limits the number of points (10 by default).
- **One process per size.** A process's memory peak is its own; sharing it would mix the sizes. The launch cost is negligible next to a program that allocates megabytes.
- **One run per point** for the logical metrics (identical each time, for a single thread); **three** for wall time, median ± dispersion.
- **Fit**, on the logical metrics only:
  - log-log slope between consecutive points, classed as constant (≈0), linear (≈1), quadratic (≈2), or "between 1 and 1.3, compared with `n log n`";
  - least-squares affine fit: `a·n + b`, with its **residual**. A zero residual on all the points is called "exact" (logically an identity, not a statistic);
  - always `empirical_estimate`, with the range of `n` where the fit was made. Never an asserted Big-O.
- **Comparison with the static range**: if `axle_cost` has a bound in `n`, it is evaluated at each point, and the column `✓` / `✗` says whether the measured value is inside it, with the **lock** (tightness) `hi / measured`.

## 4. The search for the worst case

The sweep gives the curve of **one** family of inputs. The worst case depends on the values (order, duplicates, collisions). Target: find the input that **maximises a cost** (memory peak or work) within a budget of executions.

- **Feedback**: the node counters of M4. An input is kept if it raises the maximum of a counter (the technique is that of performance fuzzers: edge coverage is replaced by the *maximum of visits*).
- **Mutation**: on the parameters of the generators (size, pattern, seed, boundary values), not on bytes.
- **Budget**: `runs` (50 by default), `timeout_ms` per run, memory ceiling.
- **Output**: the best input (the seed and the pattern that reproduce it), its complete profile, and the **margin**: `measured_worst / static_bound_hi`. A margin near 1 says the analysis is tight; near 0, that it is loose or that the search missed the worst case.

## 5. The ceilings: non-negotiable

A sweep pushes the sizes until a program blows up, and the development machine must not suffer from it (an unbounded `-j24` has already frozen it). `axle_run` already imposes a delay and an output ceiling; there is **no** memory ceiling.

| Ceiling | Mechanism | Result when reached |
|---|---|---|
| memory (committed) | Windows: Job object with `JOB_OBJECT_LIMIT_JOB_MEMORY`; Linux: `RLIMIT_AS` / cgroup if available | `capped: memory`; the measure is a **lower bound** (`verdict: degraded`) |
| time | existing (`timeout_ms`) | `capped: time` |
| output | existing (256 KiB) | `truncated` |
| processes | the Job kills the whole tree on closing | — |

The default of the memory ceiling is deliberately low (1 GiB); raising it is an explicit choice of the caller. The `cargo-capped` script (outside the repository, in the user's own tooling) is the reference implementation on Windows.

## 6. The oracle: one of the two sources is wrong

It is the mechanism that makes the whole thing trustworthy. For an execution `e`:

```text
 statique  [lo, hi]  contient  mesuré(e)        sinon : analyse non sûre, ou mesure qui oublie
 résidu    = mesuré − (prédit par les sites)    = ce qui n'est pas expliqué :
                                                  fuite, porte de la staticlib, ou LLVM
```

### The guards (each one must have been seen red without the fix)

1. **Confinement on the marked corpus.** The samples `// ALLOC_BALANCED` (217 samples carry the marker today, swept by `alloc_balanced.rs`) are compiled **at `-O0`**, measured by the profiler, and the static range of `allocated` and `retained` must contain the measure. The compile-then-run machinery of the test exists: the guard adds a comparison, not a harness.
2. **Non-vacuity.** An analysis that answers `[0, +∞)` is safe and useless. The sweep requires that a **floor share** of the samples have finite bounds, and that a bound whose lock `hi / measured` exceeds a threshold is counted. The floor is a ratchet: it only goes down by written decision (same form as `COUNTED_FLOOR` in `alloc_balanced.rs`).
3. **Mutation of the analysis.** A rule is deliberately broken (remove the loop factor, forget the `Shared` header): the confinement guard must turn red. Without this, an oracle that rejects nothing is decoration.
4. **Invariance under the optimiser.** The hooks precede LLVM: `calls` must be **equal** at `-O0` and `-O3`, and `alloc_bytes` too **except** the pairs that LLVM removes. Any difference in `calls` is a defect of the instrumentation; the difference in allocations is the gain of LLVM, which is reported.
5. **Truth of leaks.** For each marked sample that is balanced, the `leak` list of the profile is empty; for a sample that leaks by construction, it contains the expected site with its stack.

### What is not a verdict

- A gap is never attributed to "noise" before having looked at the three causes (leak, uncounted door, LLVM). The report lists them in that order.
- A multi-threaded program enters the oracle only on its totals.

## 7. Example: one body, two sources, one agreement

```text
axle_profile entry:parseRows gen:{rows: "Reverse"} sweep n=1024..65536 + axle_cost fn:parseRows
 n       mesuré alloc_B     statique [lo, hi]            ✓    serrure    résidu
 1 024        32 784        [ 16 400 , 32 784 ]          ✓    1.00 (=hi) 0
 8 192       262 160        [131 088 , 262 160 ]         ✓    1.00       0
 fuite       0 octets       retenu statique [0, 8·n]     ✓    —          la plage garde 8·n : binding `tmp` L31, preuve refusée
 → la borne haute est atteinte : l'analyse est serrée sur l'allocation, large sur la rétention.
```

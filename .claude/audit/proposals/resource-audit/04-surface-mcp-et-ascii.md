# 04 — The surface: MCP tools, annotated listing, ASCII renderings

> Last review: 2026-11-29

## What the agent must be able to ask

| Agent's question | Today | With this plan |
|---|---|---|
| how much can this body allocate, at worst? | read IR, count | `axle_cost` → ranges per site, with symbols |
| which site leaks? | `axle_own unreleased`, without size | `axle_cost`: conservative retained **and** its weight |
| where did the RAM of this execution go? | `axle profile`, terminal | `axle_profile view=memory`: tiers, sites, peak and who holds it |
| why does this line cost? | nothing | `axle_listing fn:f`: the line, the node, the decision, the count |
| what did `-O3` remove? | two dumps | `axle_matrix stage=profile`: `-O0` against `-O3`, what differs |
| how does it scale? | nothing | `axle_profile sweep`: curve, fit, static range |
| what is the stack when it overflows? | nothing | `axle_profile at=peak`: the stack, the crossing allocation |

## Naming

The server has flat names `axle_*`, and `AXLE_PROJECT_INTELLIGENCE_SPEC` proposes families (`analysis.analyze_memory`, `runtime.profiling`). This plan keeps the flat names already published; the correspondence, for the day the family proposal is adopted:

| Tool | Proposed family |
|---|---|
| `axle_cost` | `analysis.analyze_memory` (+ work) |
| `axle_profile` | `runtime.profile` |
| `axle_listing` | `analysis.explain` |
| `axle_matrix` (extended stage) | `runtime.compare` |

## `axle_cost` — the analysis without running

```text
entrée  : inline | file | project  +  fn:<nom> | body   (un corps sans main est admis)
          assume : { "n": [0, 1000000], "w": 64 }        (symboles → intervalle ou valeur)
mode    : summary | fn:<nom> | sites | tiers | stack | leaks | worst
sortie  : verdict-first ; data = le Report ; view = le rendu ASCII borné
```

- **A body without `main`**: sema accepts `EntryPoint::Optional`. The tool analyses the named function as an entry point, without requiring a complete program.
- **`assume`** is the only way to inject knowledge: it does not **prove** anything, it **restricts** the evaluation domain. The report repeats the assumptions at the head, so that a number is never read without them.
- **`worst`**: the call chain of highest cost (memory or work), with the range of each link — this is the "call stack" of the static worst case.
- Each `unknown` prints its reason and its `what_would_unblock()`.

## `axle_profile` — the measured execution

```text
entrée  : inline | file | project
run     : args, stdin, timeout_ms, memory_cap_mb      (les plafonds sont obligatoires, cf. 05)
entry   : fn:<nom> + gen:{...} | sweep:{ param, from, to, steps }      (cf. 05)
opt     : 0..3          counters: off | loops | statements | fn:<noms>
view    : summary | tree | top | flame | memory | timeline | peak | leaks | lines:<fn> | sweep | diff
at      : peak | first_over:<octets> | node:<id>           (la pile à un instant)
```

The build carries `--profile-hooks` **in the same process** as the server: the MCP already links `axle_codegen`, whose `with_profile(Profiling::On)` door it does not call yet, and does not need the `.axlemap`, because it holds the `HirProgram` (names, files, lines). The binary runs in the sandbox, under the ceilings of [05](05-entrees-et-oracle.md).

## `axle_listing` — the object that is worth the IR

It is the central piece: **one source line per output line**, with what the agent would have looked for in the IR.

```text
axle_listing fn:buildGrid  opt=0,3  profile=sweep(w=h=64)             verdict: pass
 L   NŒUD    SOURCE                         TIER   OCTETS (hi)   EXÉC   INSTR O0→O3   GARDE   NOTE
 3   n41     let cells = new i64[w*h]       heap   8·w·h+16        1     12 →  6        —       retenu → rendu
 5   n47     for (y of 0..h) {              —      —              64     7 →  2       —       trip=h (stampé)
 6   n52       let row = new i32[w]         stack  4·w            64     5 →  0       —       élidé à -O3 (alloca → registre ?)
 7   n55       for (x of 0..w) {            —      —            4096     9 →  4       —       vectorisé (vf=4)
 8   n61         cells[y*w+x] = f(x,y)      —      —            4096    14 →  3       oob 4096→0  garde prouvée par relational
 9   n66         let c = new Cell(x,y)      heap   24           4096     —            —       FUITE POSSIBLE : preuve refusée (E.1)
TOTAL INSTR  : 47 → 15       gardes de bornes : 4096 → 0      appels : 4161
```

Each column is a fact **already** computed somewhere; the listing is a **join**:

| Column | Source |
|---|---|
| NŒUD, SOURCE | HIR + `SourceMap` |
| TIER, OCTETS | [03](03-analyse-statique.md) |
| EXÉC | counters of [02](02-mesure-dynamique.md) (M4) |
| INSTR O0 | attribution IR → node, counted per node |
| INSTR O3 | **counted per function** (see limit); per node if the attribution by metadata is accepted |
| GARDE | `bounds_traps` remaining / elided, decision journal |
| NOTE | the refusal or the proof that explains the line (`Blocker`, `what_would_unblock`) |

**The honest limit.** At `-O3` SSA names do not survive, so an instruction cannot be traced back to a node. Two routes, the second being optional:

1. **By function**: the total of instructions and the guards remaining at `-O3`, set against the per-node counts at `-O0`. Sufficient for "how much did we gain here".
2. **By metadata** `!axle.node` set on each emitted instruction, in an inspection compilation only. LLVM keeps an instruction's metadata when it keeps the instruction, and loses or merges it when it combines. It is an honest approximation, which costs a guard: the optimised IR **without** the metadata must be instruction for instruction that of the unannotated build, otherwise the route is refused (same requirement as the current attribution test: the presence of the observer does not change the module).

## `axle_matrix` extended

The cell is already a vector of named counts (`Counts`): adding a `stage` is the natural extension, and the delta with respect to the base remains the same operation.

| `stage` | What the cell counts | Cost | Deterministic |
|---|---|---|---|
| `llvm`, `hir` | (existing) | compile | yes |
| **`cost`** | the static range evaluated under `assume`: bytes lo/hi, work, retained | compile + analysis | yes |
| **`profile`** | `calls`, `alloc`, `peak`, `held`, `work` after execution | compile **+ execution** | yes, for a fixed input and a single thread |

- The existing configurations serve as they are: `opt` and `without: [passes]`. The "**what LLVM bought**" is `stage=profile` at `opt:0` against `opt:3`; the "**what this pass bought**" is `without: ["licm"]` under `stage=cost`.
- Because a `profile` cell executes, the grid is **bounded**: number of cells, timeout per cell, memory ceiling, and one execution per cell (logical metrics need not be repeated).
- Cells identical to the base are not printed: the output stays readable at 4×4 as it is today.

## The ASCII renderings

Principles, in order of their importance for a model:

1. **Numbers first, bars afterwards.** The bar is a reading aid; the exact column is what is quoted.
2. **Deterministic.** Same report, same bytes: stable sort (decreasing value, then name), fixed rounding, IEC units (`KiB`, `MiB`), no date, no absolute path.
3. **Bounded.** Default width 100 columns (`width`), a byte budget like the `full` dump budget of `axle_mcp` (14,000 by default), `truncated: true` and a cursor `next` when cut.
4. **Pure ASCII on request** (`ascii: true`): the boxes `│ ├ └ █ ▁▂▃▄▅▆▇` become `| + - # . : o`.
5. **No computation in the rendering.** A rendering is a pure function of a `Report`.

### Call tree (`view=tree`)

```text
total 2.31 s   alloc 612 MiB   pic 412 MiB   calls 1 904 112                 [-O3, hooks, hook_ns=41]
main                              incl 100.0%  self   0.4%  alloc    0 B
├─ load                           incl  38.2%  self   3.1%  alloc 288 MiB  peak 288 MiB  held 288 MiB  ← tient le pic
│  └─ parseRow            ×812 340 incl  35.1%  self  35.1%  alloc 288 MiB
├─ simulate                       incl  57.9%  self   1.2%  alloc 324 MiB  peak 124 MiB  held   0 B
│  ├─ step                ×1 200   incl  56.7%  self  49.8%  alloc 320 MiB
│  └─ collide             ×1 200   incl   6.9%  self   6.9%  alloc   4 MiB
└─ report                         incl   3.5%  self   3.5%  alloc   0 B
```

### Icicle (`view=flame`) — the width is the time

```text
|main                                                                                      |100%
|load                      |simulate                                              |report |
|parseRow                  |step                                        |collide  |       |
|##########################|############################################|#########|#######|
```

A frame narrower than `width/100` is folded into its parent (`…`) so that the line stays readable; the folded sum is printed.

### Memory over time (`view=timeline`)

```text
live (MiB)   événements mémoire : 0 ──────────────────────────────────────────► 1.9 M
 412 |                                          ▄▇██▇▅▃
 300 |                              ▂▄▆▇█▇▇▇▇▇▇█████████▆▄▂
 150 |              ▂▃▅▆▇▇▇▇▇▇▇▇▇▇▇▇
   0 |▁▁▂▃▃▄▅▆▇
     +---------+---------+---------+---------+---------+
     load ──────────────► simulate ─────────────────────► report
  ▲ pic 412 MiB @ evt 1 204 330 par load > parseRow  (L14: new Row[])      pente finale: monotone
```

### Who holds the peak (`view=peak`)

```text
pic 412.0 MiB @ evt 1 204 330      franchi par  main;load;parseRow  site L14 (new Row[n])
 held                  site                         tier    part
 288.0 MiB   load;parseRow     L14 new Row[n]       heap    69.9 %
 124.0 MiB   simulate;step     L31 new Cell[w*h]    heap    30.1 %
   0.0 MiB   (reste)                                 —        0.0 %
```

### Sweep and fit (`view=sweep`)

```text
sweep entry=sortRows  param=n  ladder: 0 1 2 4 8 … 262144   (10 points, 1 exécution chacun)
   n   calls      alloc_B      peak_B       work         static hi(alloc)   ✓
 1024   2 049      32 784       16 400      183 296       ≥ 16 400+16           ✓
 8192  16 385     262 160      131 088    1 982 464                          ✓
65536 131 073   2 097 168    1 048 592   25 165 824                          ✓
 fit alloc_B : 32·n + 16        résidu 0 sur 10 points   (exact — ajustement affine)   empirical_estimate
 fit work    : ≈ n·log₂n·a      pente log-log 1.12→1.07   (n log n plausible)           empirical_estimate
 static      : alloc hi = 32·n + 16  ⇒ mesuré = borne haute   (serré)
```

### Diff (`view=diff`, `axle_matrix`)

```text
cellule            base(O0)   O3        Δ
calls              4 161      4 161     0        (les hooks précèdent l'optimiseur)
alloc_count        4 160      1         −4 159   LLVM a retiré 4 159 paires new/free (non échappantes)
bounds_traps       4 096      0         −4 096   preuve relationnelle (axle_why not:bounds → vide)
instr              47         15        −32
```

## The three façades of the same `Report`

| Façade | Renders | Consumes |
|---|---|---|
| MCP | verdict-first envelope, `data` JSON + `view` ASCII | the agent |
| CLI | `axle profile --format ascii\|json\|svg`; ASCII by default when stdout is not a terminal | the human, the CI |
| SVG | the two existing flamegraphs + the timeline | the human |

This is the shape of §X1: a `Report` computed once, three projections. The SVG stays, for the human; it is no longer the only rendering.

## The contract with the envelope

- `verdict`: `pass` (report produced), `degraded` (a ceiling cut the execution, the measure is a lower bound), `fail`, `blocked` (execution tool unavailable).
- `summary` fits on one line: `pic 412 MiB, alloc 612 MiB, 1.9 M appels ; tient le pic : load;parseRow`. An agent decides the next step with it alone.
- Each quantity carries `kind`: `static_fact` or `empirical_estimate` (the vocabulary of §X12), and the wall-clock fields are isolated so that the rest is comparable byte for byte (§92, deterministic fingerprint).

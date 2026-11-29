# 02 — Dynamic measurement: what to measure in addition, and how not to lie

> Last review: 2026-11-29

The instrumented profiler has the right architecture (hooks emitted before the optimiser, one tree per thread, a dump written at exit, a name per function attached afterwards). This file does not touch it: it **extends** it by layers, each opt-in and each called "perturbing" or not.

## M1 — Count the allocations of the staticlib

Prerequisite of everything else (§42, §493.1). The runtime's "doors" that allocate without going through a declaration that the redirection can rename:

| Door | File | Size | Residence |
|---|---|---|---|
| arena chunk | `mem/arena/chunk.rs` | `CHUNK_SIZE` (64 KiB) | free-list kept up to `MAX_FREELIST_CHUNKS` (8) per context |
| `Shared<T>` block | `mem/shared/shared_obj.rs` + `mem/recycle/shared_cache.rs` | 16 B header + payload, 16 B classes up to 1024 | the cache keeps freed blocks |
| coroutine frame, `spawn` arguments | `concurrency/frame_pool.rs` | exact size | per-thread buckets by size |
| task stack | `concurrency/stack/block.rs` | 1 MiB **reserved**, pages **committed** on demand | reserving costs no RSS |
| thread stack | `concurrency/thread/os_thread.rs` | 2 MiB | likewise |
| buffer of `axle_string_concat_n` | runtime | variable | — |

Mechanism: each door calls `profile::note_runtime_alloc(kind, bytes)` / `note_runtime_free(kind, bytes)`. A non-profiled build pays only a **relaxed atomic load** of "the profiler is armed" (the flag that `is_active` already reads). The `kind` is an enum of **tiers**: the dump finally distinguishes `arena`, `shared`, `frame`, `stack_reserved`, `stack_committed`, `heap`, `huge`, `string_pool`.

Two consequences to write in the report, not in a comment:

- a task stack is counted **twice** (reserved / committed) — only the second is RSS;
- the cache does not return memory: `freed` ≠ `returned to the OS`. The report gives both columns (`live`, `resident`), the second bounded by the capacity of the caches.

The guard is that of §42: `frees == allocs` becomes a correct gate again on the `ALLOC_BALANCED` corpus (floor of 90 samples), and the `async` subsystem stops being at `N/0`.

## M2 — Attribution to the **site**, not only to the function

Today a path says "`hot()` requested 400 MB". It must say "line 14, the `new i64[n]`".

`alloc_track.rs` already keeps, per pointer, the call path of the allocation (it serves the double-release diagnostics). The extension is one column: `site: SiteId`, set by a call `__axle_prof_site(site)` that codegen emits **just before** each allocation of a profiled build and that the runtime consumes (per-thread value, reset after use).

- **Why not an extra argument.** The redirection renames declarations at module level; giving a `site` to the signature of `malloc` would multiply the variants. A separate call is the only move that touches no signature.
- **Where.** Codegen emits it from the allocation lowerer, which knows the node (`HirNodeId`) it transcribes: nothing is derived (CONV-001). The table `SiteId → (function, node, span, kind)` is written into `<binary>.axlemap` v2, by the driver, which has the `SourceMap`.
- **Side benefit: the leak table.** Each pointer still alive at exit is a triple (site, path, bytes). It is the list of leaks **with their stack**, with no extra buffer: the per-pointer table exists.

## M3 — A bounded time series, a peak that knows who holds it

**The series' clock is logical**: the number of memory events (allocation + release) since the start. It is deterministic, hence comparable from one run to the next; wall time is a separate column.

- **Series.** A sample `(clock, live, alloc_total)` every `stride` events; when the buffer reaches 4096 points, one point in two is dropped and `stride` doubles. Bounded, deterministic, no allocation after arming.
- **Peak.** The global counter `live` keeps its maximum. When it exceeds the previous maximum by at least 1 %, the runtime copies `live` of **each node** (O(nodes)) into a single snapshot — the last one, hence that of the highest peak — with the clock and the path of the allocation that crossed it. The amortisation is logarithmic in the growth.
- **What it allows.** "The peak is at 412 MB at event 90 211; here is who held what at that instant, from the biggest to the smallest; here is the stack of the allocation that crossed it." This is the question the current profile cannot ask, because `profile_dump::top` sums each function's per-path `peak_live`, and those peaks need not have happened at the same time.
- **Leak.** A series whose `live` never comes back down between two points of the same path is flagged "monotone"; it is not a verdict, it is a hint with the event range.

## M4 — Exact execution counts: the logical clock of the CPU

The wall time of a function is not quotable; **the number of times a line ran** is. The node counters are the piece that makes the annotated listing ([04](04-surface-mcp-et-ascii.md)) an exact object.

| Level | What is counted | Perturbation |
|---|---|---|
| `off` | nothing beyond the function entries (already there: `calls`) | none more |
| `loops` | loop-body entries and `if` arms | one increment per iteration |
| `statements` | every HIR statement | maximal |

- **Emission.** At the point where the attribution already observes (`expr/dispatcher.rs`, and `stmt/dispatcher.rs`, which the attribution page notes as not wired): the dispatcher takes the node identifier and emits `atomicrmw add monotonic` on a global array of `u64`. **The dispatcher decides nothing**: it transcribes the identifier that sema attributed, and the selection (`loops` / `statements`, or "only `fn:foo`") is a parameter of the build, not a derivation from the shape of the HIR.
- **Identity of a counter.** A dense `CounterId`, minted at emission, written into `.axlemap` v2 with `(function, node, span, kind)`. Never a table indexed by `HirNodeId` on the runtime side: node ids are not an index (their uniqueness is a contract that ten tables already carry, and a re-materialised node gives an unknown id).
- **The price, stated.** An `atomicrmw` in a loop **forbids vectorisation** and hampers inlining. The report carries `perturbation: {counters: statements, vectorise: no}` and the default mode is `off`. This is also why the restriction to named functions exists: one measures the suspect loop, not the whole program.
- **Deterministic rendering.** `work(line) = counts × static weight of the node` gives a "logical CPU" identical from one machine to another. The weights are model constants ([03](03-analyse-statique.md)), never measurements.

## M5 — The stack: depth and native bytes

The entry hook reads the address of a local variable: that is the stack pointer at the call, at no measurable cost. Per thread and per node, the minimum is kept, hence:

- **`stack_bytes`** of a path = stack pointer of the first frame − minimum reached;
- **`depth_max`** = maximum depth of the shadow stack (already known, never exported);
- the **headroom** of a task = `1 MiB − stack_bytes`, which answers "does this recursion fit in a task?" without overflowing a stack to find out.

## M6 — Wall time, corrected for the instrument

The hooks cost two clock reads and a lock per call. At start-up, the runtime measures `hook_ns` (a million empty pairs) and the dump carries it. The report shows `self_ns` **and** `self_ns − calls × hook_ns` (bounded at 0), the label `empirical_estimate` and the sentence "overestimates short and very frequently called functions". This does not make the measurement exact; it prevents a function of one instruction from looking hot because it is called ten million times.

## M7 — Exception paths

The exit hook is emitted only on a clean exit (`prof_hooks.rs`). The shadow stack is repaired only at the next enclosing exit. The fix is local to `catch`: reread `prof_depth_slot` at the entry of the handler and call `__axle_prof_exit` with it. **Guard**: a sample that catches and then calls `h()`, whose dump must contain `g;h` and never `g;f;h`.

## M8 — The format `axle-profile 2`

Text, as today: it is written once, a reader consumes it, and a human can open it. The header is the shared constant `axle_common::abi::profile_format::HEADER`, which goes up to `# axle-profile 2`; the reader refuses a version it does not understand.

```text
# axle-profile 2
meta   clock=logical+wall hook_ns=<n> counters=loops opt=3 target=<triple> threads=<n>
thread 0 main
node   12;7;3 <calls> <self_ns> <alloc> <live> <peak> <stack_bytes>
tier   12;7;3 <tier> <alloc> <count> <live> <resident>
site   12;7;3 <site> <alloc_bytes> <count> <peak>
count  <counter_id> <hits>
series <clock> <live> <alloc_total>            # up to 4096 lines
peak   <clock> <live> 12;7;3                   # the path that crossed the peak
held   12;7;3 <site> <bytes>                   # who held what at that instant
leak   12;7;3 <site> <bytes>                   # still alive at exit
```

The columns of `node` do not change order; a new column is added on the right. The line keyword and the column order go through `profile_format`.

## What the measurement does not do, and says so

- It does not measure the shipped program: `perturbation` is a field of the report.
- It does not see inside a Rust native: the time there is the `self_ns` of the caller.
- It says nothing about locks: a thread parked on a `synchronized` has no column.
- A multi-threaded program has deterministic **totals** and a **peak** that is not; the report carries `nondeterministic: peak (threads)`.
- LLVM can remove an allocation / release pair at `-O2` (the redirected declaration keeps its allocator attributes). The measurement is therefore that of the **optimised** binary; the difference between a profile at `-O0` and one at `-O3` is exactly what LLVM bought.

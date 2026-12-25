# Perf ⚡

> One of the seven thematic files of the ledger. The `§N.M` numbers are
> **stable identifiers**: they do not follow the order of the document and do not change
> when an entry moves file. The table that says which file each id lives in is in
> [`README.md`](README.md).

*Throughput gains; safe by omission today (no correctness regression). The catalogue by
missing fact, with the prerequisite that blocks each lever, lives in [`optimisations.md`](optimisations.md).*

Entries are grouped by the nature of their cost: values and bounds, allocation and
ownership, calls and LLVM attributes, loops, concurrency runtime, inputs and outputs,
size and build time. Each entry carries a **Cost** (🔴 hot path, 🟡 occasional, 🟢 cold).

## Index

| id | Title | Cost | Area |
|---|---|---|---|
| 306 | `floorDiv` keeps a corrected `sdiv` where an `ashr` suffices | 🟡 | sema + codegen |
| 308 | A field of `self` read through a raw pointer is reloaded at every iteration | 🔴 | codegen + sema |
| 309 | An `axle_panic_*` exit takes the loop out of the vectoriser (stable callees, direct or by trait, are delivered; the callees that loop and the non-scalar stores remain) | 🔴 | sema bounds + transforms |
| 310 | `default<O3>` is not at a fixed point (the vectoriser tail is delivered, the second pass remains) | 🟡 | LLVM pipeline |
| 312 | `floorToInt() as i32`: 64-bit saturating conversion then truncation | 🟡 | stdlib + codegen |
| 315 | `i64` index to `i32`: `shl 32` / `ashr` before the `gep` | 🟢 | sema bounds |
| 316 | By-value aggregates: `extractvalue` and SLP noise | 🟡 | codegen ABI |
| 317 | IR noise: `fadd contract 0.0`, `assume` at `-O3`, `vectorize.enable=false` at `-O1` | 🟢 | codegen |
| 319 | `main` frees just before `__axle_exit(0)` | 🟢 | sema memory |
| 322 | TBAA: an array element and a field of the same type share a leaf | 🟡 | codegen metadata |
| 323 | The default level `-O1` leaves 1.1× to 2.7× on numeric code | 🟡 | LLVM pipeline |
| 324 | `f64x8.fma` becomes eight `fma` calls from libm at the baseline target | 🟡 | simd + runtime |
| 1108 | A bounds precheck on a `While`/`DoWhile`/`ForOf` is never discharged relationally | 🟢 | sema bounds |
| 1109 | The lane indices of `gather(buf, i0, …)` carry no bounds or signedness verdict, so every lane is checked | 🟢 | sema bounds |
| 1110 | A lane of a vector masked as a whole indexes a table whose length is prechecked, and the guard stays | 🟡 | sema bounds |
| 1111 | A `for (i of 0..n)` counter is not proved non-negative after an `n < 0` exit: the inventory keeps the guard, and `-O1` pays it | 🟢 | sema bounds |
| 1112 | An index `i * n + j` is proved by a precheck redone at every turn of the outer loop, not once before it | 🟢 | sema bounds |
| 1114 | A field allocated with a constant count in a generic class has no known length, so a table class cannot be generic over its element | 🟡 | sema bounds |
| 1115 | A function that returns an owned value cannot be entered by a switch, so a hot caller pays the switch and an opaque call at every pass | 🔴 | sema multiversion |
| 1120 | A hot loop whose body is too large to inline still has its cold hit tails inlined into it by LLVM, and the loop-carried state spills to the stack | 🔴 | sema heat + codegen |
| 1121 | A loop re-reads what does not change: an array length, a guard on a second array, a result returned through fields | 🟡 | sema bounds + codegen |
| 1122 | A large result is copied field by field | 🟡 | codegen ABI |
| 1123 | `v as i32` used as a floor costs nine instructions, and an `f32` compared with an inexact literal is widened to `f64` | 🟡 | sema numeric + codegen |
| 1124 | Scalar shading code is compiled for the baseline x86-64-v2 only, and the per-CPU copies cover vector loops alone | 🟡 | sema multiversion + runtime dispatch |
| 1125 | With eight codegen units the dev build emits about 1.8 times the machine code of the installed compiler for the same program | 🟡 | codegen units |
| 1126 | The cost of `simd_multiversion` on a large project is not measured | 🟡 | sema multiversion |
| 1130 | A `while (i <= n)` whose `n` the call sites bound is runtime-unrolled with a remainder: the ceiling `short_trip` proves arrives after `loop_unroll` decided | 🟡 | sema loops |
| 325 | `StringBuilder._reserve` grows by an explicit copy, and what a `realloc` would recover is unmeasured | 🟢 | stdlib + sema |
| 328 | A class with a base always pays the pre-constructor `memset`: a `throw` allocates through `calloc` | 🟢 | sema + codegen |
| 330 | No multiversioning of auto-vectorised loops (v2 baseline against a modern CPU) | 🟡 | runtime + codegen |
| 395 | `ArrayList.removeAt` reallocates the whole buffer at each removal | 🟡 | stdlib + sema |
| 396 | `indexOf` / `lastIndexOf` are naive scans, and `charAt(i)` is O(n) | 🟡 | stdlib |
| 356 | `huge_calloc` forcibly populates a mapping that `calloc` would leave lazy | 🟡 | runtime |
| 668 | The arena: safety base, closure hole, doc drift | 🟡 | sema memory + docs |
| 669 | An argument lent to a call disqualifies the arena loop and the frame array | 🔴 | sema memory |
| 671 | An arena array whose elements are freed has no finaliser | 🟡 | sema + codegen + runtime |
| 672 | The owned child of an arena container built by a call (not inlined) is forced onto the heap | 🟡 | sema memory |
| 674 | A small object returned then freed by the caller goes through the heap | 🟡 | sema memory + codegen |
| 358 | A frame buffer weighs on the stack of a recursive function | 🟢 | sema + codegen |
| 359 | The `ArrayList` growth clones the guard of its copy in each inlined call | 🟡 | stdlib + sema |
| 360 | The bounds of `main` in `dijkstra_heap` survive `-O3` | 🟡 | sema bounds |
| 304 | At `-O1`, the inliner duplicates live bounds and nothing folds them | 🟡 | LLVM pipeline |
| 213 | The difference kernel cannot state a product of two fields | 🟡 | sema bounds |
| 212 | No "one field ≤ a constant" form in the class invariants | 🟡 | sema bounds |
| 528 | The class invariants are checked by re-resolving each method at every round | 🟡 | sema bounds |
| 530 | The ownership facts are rebuilt by each pass that reads them | 🟡 | sema memory |
| 640 | An image stencil keeps a trap per load: the index is a carried variable (`at = at + 3`) or `base + clamp(k)`, not the counter | 🔴 | sema bounds |
| 546 | `x as i32` on a float just bounded by `min` / `max` stays a `fptosi.sat` | 🟡 | sema ranges + codegen |
| 547 | A small helper taking a struct by value is not inlined into the per-pixel loop that calls it twice | 🟡 | inliner |
| 565 | A local alias of a `Shared<T>` field keeps its atomic inc/dec pair at every round, while `self` holds the object | 🔴 | sema memory + codegen |
| 566 | The array length load stays in the loop behind the first guard | 🟢 | codegen bounds |
| 568 | At `-O0`, the bounds guards that sema has proven are emitted anyway | 🟢 | sema bounds + codegen |
| 569 | A masked or affine index in two counters keeps its guard up to `-O3` | 🟡 | sema ranges |
| 570 | `x.sqrt()` on an `f32` goes through a stdlib function, on an `f64` through the intrinsic | 🟢 | sema intrinsics |
| 571 | A float proven positive does not give a positive index once converted | 🟡 | sema ranges |
| 574 | A "vectorised" transcendental falls back to scalar libm calls: no vector maths library | 🔴 | SIMD runtime + codegen |
| 575 | One-instruction operations have no name in the language: `fma`, `copysign`, `clamp`, rotations, bit counting | 🟡 | maths stdlib + language |
| 577 | `@float(fast)` does not enable reciprocal estimates: `x / sqrt(y)` stays a root and a division | 🟡 | codegen attributes |
| 578 | `cbrt` is a scalar libm call that blocks the vectorisation of its loop | 🟢 | maths stdlib |
| 643 | An index `base + i` whose `base` does not move in the loop is taken for a scattered access and gets ×8 unrolling | 🟡 | sema loops |
| 644 | Almost all functions carry `inlinehint`: the IR doubles at `-O2` as a fallback | 🟡 | sema inline |
| 6.8 | Build time is the backend, and the backend is the bounds | 🔴 | sema bounds → codegen |
| 6.0 | LLVM metadata blocked on the engine side (`range`, `!range` enum) | 🔴 | kernel + codegen |
| 6.3 | Residual `!dereferenceable` and `!alias.scope` / `!noalias` | 🔴 | codegen metadata |
| 6.2 | Sema → HIR: decisions still in codegen (`tbaa`, alignment) | 🟢 | sema/codegen |
| 119 | A thread-local `Shared<T>` pays the shared path (allocation elision lost) | 🟡 | sema tier + codegen |
| 271 | Atomic counters in thread-confined code | 🟡 | codegen |
| 217 | Five refcount guards per iteration, not eliminable | 🟡 | codegen + runtime |
| 272 | Pointer base from an `i64`: provenance lost, `align 1` | 🟡 | codegen |
| 185 | Arena-less task that still mints its `ArenaSlot` | 🟡 | runtime |
| 6.1 | Arena tier: promotion of the owned graph to widen | 🔴 | sema escape |
| 6.1b | Arena tier: dead ABI code and two cursors over the same bytes | 🟢 | runtime |
| 6.11 | Cross-language LTO to inline the allocation cache | 🟡 | runtime + link |
| 6.4 | Long-tail IR optimisations: LSR, stack array, DSE, CSE, LICM, reduction | 🔴 | sema transforms |
| 5.8 | Scalar optimiser follow-ups: TRE, LICM, CSE, peephole | 🟡 | sema transforms |
| 15.9 | Catalogue of opportunities (sprint-02 audit) | 🟡 | reference |
| 6.5 | Emission shape: aggregates, epilogue, `stamp_type_id`, enum payload, lifetime | 🟡 | codegen |
| 6.10 | Density of a class hierarchy | 🟢 | layout |
| 186 | `build_by_trait` derived several times per compilation | 🟢 | sema |
| 269 | Nothing says that a function runs only once | 🟡 | sema |
| 125 | `Console::print*`: one native call per write, buffer not controlled | 🔴 | runtime I/O |
| 145 | The injector is a single `Mutex<VecDeque>` | 🔴 | concurrency |
| 146 | The end of an offload job wakes all parked carriers | 🟡 | concurrency |
| 148 | A distributed `spawn` followed by an `await` costs far more than the local one | 🔴 | concurrency |
| 149 | The carrier that boots runs none of the tasks it launches | 🟡 | concurrency |
| 168 | A team launched in a burst: clumping onto a small number of threads | 🟡 | concurrency |
| 179 | The end of an offload does not wake a carrier parked on its event queue | 🟡 | concurrency |
| 180 | A task deadline is not removed when the task resumes ahead of it | 🟡 | concurrency |
| 181 | `close()` broadcasts the abandon to all event-loop threads | 🟡 | network |
| 182 | A blocking `accept()` keeps an offload worker and polls | 🟡 | network |
| 183 | A blocking read/write always takes a worker and a copy | 🟡 | network |
| 184 | A bounded name resolution costs a worker, a thread and a channel | 🟢 | network |
| 199 | A blocking stream wakes its worker at each idle slice | 🟡 | network |
| 187 | The carrier pool size ignores a cgroup's `cpu.max` quota | 🟡 | host |
| 208 | The injector looks for the oldest task of a carrier by scanning | 🟡 | concurrency |
| 95 | No measure of heap drift over time | 🟢 | measurement |
| 6.9 | Floor of a binary: what remains after weaning off `std` | 🟡 | runtime + link |
| 470 | An access `get(i) ?? d` on a collection keeps its bound since `size()` is `i64` | 🟡 | Values and bounds |
| 646 | About ten checks each walk the whole program on their own | 🟢 | Compile time on the sema side |
| 647 | Three walks written by hand next to a shared gate | 🟢 | Compile time on the sema side |
| 368 | A trait applied or generic keeps its `switch` per site | 🟡 | Memory, measurement and binary |
| 561 | An AST `Statement` weighs 384 bytes and an `ExpressionKind` 112: every node pays for its largest variant | 🟡 | Memory footprint of the compiler |
| 562 | Each codegen unit adds about thirty MB to the peak of a build | 🟡 | Memory footprint of the compiler |
| 884 | The ICF section partitioning is gated on Linux, while the `--icf` flag is passed on every non-macOS ELF | 🟢 | Open items consolidated from the audits |
| 885 | Read-only constants are not partitioned, so dead stdlib constants survive `--gc-sections` | 🟡 | Open items consolidated from the audits |
| 886 | `main` keeps default visibility, so it is exported in `.dynsym` | 🟢 | Open items consolidated from the audits |
| 887 | The Rust staticlibs rely on rustc's default function and data sections | 🟢 | Open items consolidated from the audits |
| 888 | No observability for what `--gc-sections` removes | 🟢 | Open items consolidated from the audits |
| 891 | A `match` arm carries no branch weight, so its cold arms are laid out as likely | 🟡 | Open items consolidated from the audits |
| 892 | The refcount null-skip branch is not weighted | 🟢 | Open items consolidated from the audits |
| 893 | The `switch` of the enum drop and of the trait dispatch carries no weight (deferred) | 🟢 | Open items consolidated from the audits |
| 894 | A `tail` call is not a guarantee: mutual tail recursion grows the stack on every backend level | 🟠 | Open items consolidated from the audits |
| 895 | Indirect calls in tail position are never marked `tail` | 🟢 | Open items consolidated from the audits |
| 930 | Inline: a purity gate on the arguments of a substituted call | 🟡 | Open items consolidated from the audits |
| 931 | Auto-vectorisation: strided and gather accesses need a gather vector op | 🟠 | Open items consolidated from the audits |
| 932 | Auto-vectorisation: widening lane-wise conversions need a conversion vector op | 🟠 | Open items consolidated from the audits |
| 933 | Array fill: the `ArrayFill` statement has no `lower_mode`, so every fill lowers the same way | 🟢 | Open items consolidated from the audits |
| 934 | Array copy: a parameter-to-parameter copy is never `memcpy`, because the alias map does not read the `noalias` fact | 🟡 | Open items consolidated from the audits |
| 935 | Allocation tiers: an arena allocation whose container is stack-promotable never reaches the stack | 🟠 | Open items consolidated from the audits |
| 936 | Allocation tiers: `ArrayRepeat` with a non-byte-replicable fill cannot take the stack path | 🟡 | Open items consolidated from the audits |
| 937 | Allocation tiers: the arena pass skips lambda bodies because their capture set is opaque | 🟡 | Open items consolidated from the audits |
| 938 | Trait dispatch: a `switch` over the receiver's type tag where a per-trait vtable array would do | 🟢 | Open items consolidated from the audits |
| 939 | For-of over a nullable range is rejected by a shape test that peels nothing | 🟢 | Open items consolidated from the audits |
| 940 | Array element storage: a debug-only guard that the storage type agrees with the HIR mapping | 🟢 | Open items consolidated from the audits |
| 953 | Arena chunks have a fixed 64 KiB size: a scope above it makes a cascade of chunk allocations | 🟡 | Open items consolidated from the audits |
| 954 | The arena freelist keeps at most 8 chunks: a loop over a larger scope re-allocates the excess every iteration | 🟢 | Open items consolidated from the audits |
| 956 | `synchronized` re-entrance pays the registry round trip; the lock word should live in the object | 🟡 | Open items consolidated from the audits |
| 957 | `StringBuilder`: a float and a boolean go through throw-away strings, and there is no capacity constructor | 🟡 | Open items consolidated from the audits |
| 958 | The map's growth check runs before the key probe, so an overwrite at the load threshold grows the table for nothing | 🟡 | Open items consolidated from the audits |
| 959 | A new `HashMap` allocates three arrays at construction, even when it stays empty | 🟢 | Open items consolidated from the audits |
| 960 | The SIMD probe loop is copied in seven methods of the map; a shared helper is blocked by a memory-ownership rule | 🟢 | Open items consolidated from the audits |
| 973 | Design targets without a measurement: per-task memory ceiling, carrier local queues | 🟢 | Open items consolidated from the audits |
| 1234 | Making and dropping an array costs time in proportion to its size, a hundred times the C cost at 8 KiB | 🔴 | Requested by a server program |
| 1235 | A loop that leaves at the first match is never vectorised: search, equality, first difference | 🔴 | Requested by a server program |
| 1236 | A method loop that reads `self.w` and stores through `self.out[i]` stays scalar: five times slower than with two locals | 🔴 | Requested by a server program |
| 1237 | A `string` does not remember its hash: a map lookup reads the whole key again each time | 🟠 | Requested by a server program |
| 1238 | Two stores side by side, `out[2 * i]` and `out[2 * i + 1]`, are not vectorised: ten times slower than an interleaving shuffle | 🟠 | Requested by a server program |
| 1239 | A division by a number that does not change in the loop is done in full at every turn | 🟡 | Requested by a server program |
| 1240 | A graph of objects dropped together is released one block at a time | 🟠 | Requested by a server program |
| 1241 | An array filled whole by a copy loop is zeroed first | 🟡 | Requested by a server program |
| 1242 | The position of the least element, and a copy in reverse order, are left to scalar code | 🟢 | Requested by a server program |
| 1247 | Splitting into codegen units makes LLVM do several times the work: a server never finishes at the default | 🔴 | Requested by a server program |

---

## Values and bounds

### 306. `floorDiv` keeps a `sdiv` followed by its sign correction where an `ashr` suffices 🟡

**Cost** 🟡 (the hottest path of a voxel program, per access).

**The fact.** The floor division, written without a primitive
(`q = a / b; if (a - q * b < 0) { q--; }`), produces, for a power-of-two divisor, an
`sdiv` followed by its correction, where an `ashr` gives the same quotient. LLVM does not
recognise the "truncated then corrected" idiom: `sdiv`, `shl`, `sub`, `ashr 31`, `add`
instead of a single `ashr`.

**What is done.** The counterpart `wrap` (`m = v - (v / s) * s; if (m < 0) { m += s; }`)
is bounded to `[0, s - 1]`: `range` reads `x - (x / d) * d` as `x % d`
(`range/remainder.rs`) and refines the environment by the condition on each branch of an
`if` (`range/narrow.rs`). The ring index `wrap(cz) * 17 + wrap(cx)` is `[0, 288]` and loses
its trap when `wrap` is in the body of the caller. Guards:
`remainder_corrected_index_needs_no_trap.axle` against
`remainder_uncorrected_index_keeps_trap.axle`, read by `remainder_index_ir.rs`.

The same bounding crosses a method call: `wrap` is a class method called through a binding
(`view.wrap(z)`), and `eval` reads the return summary of the `Method` target, which the
producer publishes without premise when the body bounds its result whatever the argument
(`range/callees.rs`, `shared/return_summary.rs`). Guards:
`remainder_method_index_needs_no_trap.axle` against
`remainder_method_unbounded_index_keeps_trap.axle`, read by `return_summary_ir.rs`.
Reading a parameter rewritten by the body no longer uses its input seed
(`param_copy_rewritten_return_keeps_trap.axle`). On voxel at `-O3`, the calls
`axle_panic_oob(i64 _, i64 289)` go from 86 to 0. A guard whose length is a heap array
header is not a constant for `maybe_elide`: it goes through the `llvm.assume` placed on a
call's argument, which LLVM then folds.

**Where.** `crates/2-sema/axle_sema_passes/src/hir_analyses/bounds/range/` ;
`crates/2-sema/axle_sema_passes/src/hir_passes/numeric/` (where the rewrite would live).

**Docs.** `docs/internal/sema/analyses/value-range/range.md`,
`docs/internal/codegen/optimization/const-div.md`.

**Missing fact.**

1. The `ashr`. The idiom is a pair of declarations (`let q = a / B`, then
   `if (a - q * B < 0) { q-- }`); `abs_idiom` provides the model for a pair rewrite, but the
   pre-check table runs **before** `inline_trivial`. In `floorDiv(self, a, b)` the divisor is
   a parameter: the literal `16` exists only once the function is inlined into the caller,
   where no rewrite runs again. One needs either a shape pass after inlining (with constant
   propagation), or a surface primitive (`floorDiv` / `floorMod`, a language decision).
   Without one of the two, no rewrite is tenable.

**Guard.** For 1: a `compile_pass` sample of `floorDiv` by 16 whose final IR no longer
contains an `sdiv` (IR test modelled on `float_div_ieee_ir.rs`). Red today.

**Depends on.** §6.8, §213.

---

### 304. At `-O1`, the inliner duplicates live bounds and nothing folds them 🟡

**Cost** 🟡 (code size and number of duplicated traps, not direct execution time).

**The fact.** The `llvm.assume`s that sema emits for an elided guard are consumed by
nothing at the default level: the `-O1` spec (`always-inline,inline,mem2reg,sroa,early-cse,simplifycfg`)
carries neither InstCombine, nor CVP, nor GVN. The cost-model inliner therefore duplicates
each remaining guard into its callers. `-O2` duplicates fewer, but `-O3` pays more than
`-O1`. The count pattern `^ *call void @axle_panic_oob` does not see the
`tail call void @axle_panic_oob` that `-O2`/`-O3` emit: count without an anchor.

**Where.** `crates/3-codegen/axle_codegen_lowering/src/expr/args.rs`
(`announce_arg_range`, emission of the `assume`s); `axle_codegen_lowering/src/optimization/intrinsics/assume.rs`
(the `@llvm.assume` helper); the `-O1` spec is `OptLevel::pass_pipeline_spec` in
`crates/3-codegen/axle_codegen/src/compiler/machine_level.rs`, executed by `axle_codegen_llvm_kernel/src/machine/passes.rs`.

**Docs.** `docs/internal/codegen/optimization/attrs-fn.md`,
`docs/internal/codegen/optimization/const-div.md`.

**Repro.** In `voxel-axle`: `for O in 0 1 2 3; do axle build -O $O --emit=llvm
-o <scratch>/v.ll; grep -cE 'call void @axle_panic_oob' <scratch>/v.ll; done`,
without the `^` anchor.

**Missing fact.** The bounds that sema emits as `assume`s should have been proven by sema
(§6.8); failing that, no pass at the default level consumes them.

**What blocks.** The choice to add a simplification pass at the default level (a pipeline
decision), or the proof on the sema side (§6.8).

**Guard.** A count of traps per level on a real program, tail calls included; red if the
total at `-O1` or `-O3` exceeds that of `-O2`.

**Secondary observations, not concluded.** `VkLayout_verify`, in a window library, weighs far more than
the following function in raw IR: source shape or emission bloat, not settled. A raw `diff`
between `-O1` and a level ≥ 2 is dominated by the renumbering of the `!tbaa` / `!prof`
metadata: knowing this avoids a false regression.

**Depends on.** §6.8.

---

### 213. The difference kernel cannot state a product invariant 🟡

**Cost** 🟡 (one guard per access on a 2D buffer).

**The fact.** `RenderTarget.depthAt` reads `depth[(y as i64) * self.w + x]` under an
explicit test `x < w && y < h`. The bound would disappear if the engine held
`depth.length == w * h`, which the only two sites that allocate the buffer do. The domain
reasons in differences and in length equalities between fields; a product of two fields is
not a form it knows how to write.

**Where.** `crates/2-sema/axle_sema_passes/src/hir_analyses/bounds/relational/invariant/invariant_solve.rs`
(`field_edges`).

**Docs.** `docs/internal/sema/analyses/relational/invariants.md` (section « Class invariants »).

**Missing fact.** A product form in the domain or, less ambitious and perhaps sufficient:
make `length` a field of the buffer, written at each allocation, so that the relation becomes
`len == field` again.

**What blocks.** A shape decision for the relational domain (sema).

**Guard.** A domain test on `len == w*h` under `x < w && y < h`, plus a sample whose IR loses
the bound. The tier `hir_analyses::length::field_len`
(`crates/6-tools/axle_cli/tests/integration/field_len_ir.rs`) already tracks the length of an
array field; it remains to establish whether it covers the product `w*h`.

**Depends on.** §212, §306.

---

### 212. The invariant engine has no "one field ≤ a constant" form 🟡

**Cost** 🟡 (array guards at each access through a count field).

**The fact.** The class-invariant tier derives and checks relations between two fields
(`len ≤ cap`, `cap == data.length`). No form represents a field bounded by a **constant**
(`lampCount ≤ MAX_POINT_LIGHTS`, `lq` bounded by `QUEUE_CAP`), although each write site
guards that field.

**Where.** `crates/2-sema/axle_sema_passes/src/hir_analyses/bounds/relational/invariant/invariant.rs`
(`invariant_fields`, inference); `invariant_solve.rs` (`field_edges`, to be extended by a
half "a single field ≤ constant").

**Docs.** `docs/internal/sema/analyses/relational/invariants.md`. The tier
`invariant/static_lengths.rs` already covers the array with a declared length
(`items : i32[8]`); the residue is the count field whose bound is a constant set at each write.

**Repro.** Voxel build `-O2`: two sites `axle_panic_oob(…, 65536)` on the pop of a bounded
queue; `8|16|32` literals in a software renderer (`Scene.lightAt`, `addLight`).

**Missing fact.** `field ≤ constant` at all write sites, already guaranteed by the guard of
each write.

**What blocks.** Nothing external: the extension of `field_edges`. The ceiling is a literal
or a class constant, not another field.

**Guard.** A unit test on the derivation (a field bounded by a constant at all its write
sites produces the relation); a sample whose IR loses the bound.

**Depends on.** §213, §306.

---

### 6.8 Build time is the LLVM backend, and the backend is the bounds-checks 🔴

**Cost** 🔴 (size and build time; the traps are on the hot path).

**The fact.** On a real program, emission (`obj-emit` → backend) takes the majority of the
build time, the front-end about a third, the linker a small share. The module is large for an
identifiable reason: a major share of the program's calls are `axle_panic_oob` traps; each
costs a header GEP, a `load`, an `icmp`, a branch and a dedicated block. No LLVM pass
misbehaves: the cost follows the number of instructions and blocks.

**Why the bounds are not discharged.** On the ideal case
(`for (i of 0..n) a[i]` over `new i64[n]`) the passes `bounds_dom`, `bounds_redundancy`,
`range` leave just one. On a real program they leave hundreds, and `-O2` removes only a
further fraction.

**The distribution (mechanism).** `axle_why not:"bounds check"` files a `Decision` per bounds
pass; `Declined(Blocker)` names the missing premise. The dominant blocker is
`NoRecognisedLengthAccessor`: sema cannot read the length of the receiver. The other blockers
(`NoUpperRelation`, `LoopContainsCall`, `BoundNotLoopInvariant`, `ObligationNeverPosed`) name
distinct premises.

**Four corrections to keep.**

1. A refusal is filed per pass and per obligation: six passes ask the question about the same
   access. The number of refusals overestimates the number of accesses to handle.
2. The HIR sites are fewer than the traps emitted: an inlined site is emitted once per copy.
3. A single workstream (reading the length of the receiver) covers the large majority of the
   refused sites.
4. A verdict without a node (`len_source`, "no local carries a known count") is placed by its
   function; `decision_json` prints both locators.

**Parallelism (in place).** Emission is parallelised at the HIR level (`ir-build`, `llvm-opt`,
`obj-emit`): inkwell's `Context` is not `Send`. `hir_analyses::inline_decision` stamps the
weight of a function, since the HIR body does not say the cost of the IR (the expansion of
`alwaysinline` callees decides). The binary first builds the whole-program module, reads the
surviving symbols, and partitions only those. Two globals are state (arena cursors, hash
keys): `axle_codegen_lowering/src/state/shared_state.rs` holds them as a single instance.

**Already gained on the length.** `field_len` (an `Optimise` analysis) proves that a field
whose every assignment allocates the same constant count carries that count; `bounds_dom` keys
on the emitted predicate rather than on the shape of the receiver; `range` reads the stamp
instead of re-deriving the length (CONV-001).

**Where.** `crates/2-sema/axle_sema_passes/src/hir_analyses/bounds/` (bounds passes, `range`,
`relational`, `loop_bounds_hoist`); `crates/2-sema/axle_sema_passes/src/hir_analyses/dispatch/inline_decision.rs`;
`crates/2-sema/axle_sema_passes/src/hir_analyses/length/len_source.rs` (the length read by sema);
`crates/3-codegen/axle_codegen_lowering/src/mem/index/length.rs` (`emit_bounds_trap`);
`crates/6-tools/axle_cli/tests/integration/field_len_ir.rs`.

**Docs.** `docs/internal/sema/analyses/` (bounds and `lowering-stamps.md`),
`docs/internal/codegen/optimization/`.

**Missing fact.** The length of the receiver, read by sema, for `recv[i]` accesses whose
length is a recognised accessor; then the class invariants (§212) for the count fields.

**What blocks.** `NoRecognisedLengthAccessor`: a size accessor the analysis does not yet
recognise. `axle_matrix` accepts only `inline` / `file`: it does not measure a multi-crate
program, so the HIR↔IR comparison on a real program is not reachable.

**Guard.** `axle_why` measurement per blocker on the reference program; red if the dominant
blocker does not drop; IR tests `field_len_ir.rs` and `relational_*_ir.rs`.

**Depends on.** §306, §212, §304, §6.9 (size).

---

### 6.0 LLVM metadata — the levers blocked on the engine side 🔴

**Cost** 🔴 (a lost interval is paid at each call).

**The fact.** Two facts that `axle_sema` already proves have no LLVM vehicle reachable from
`axle_codegen`. Each is blocked on a missing primitive, not on a missing proof.

- **`range(iN lo, iN hi)` as a parameter attribute on a call site (LLVM 19+).** It is the only
  sound vehicle for a flow-sensitive interval: carried by the call, so it does not survive a
  hoisting as a `!range` on a load would. The fact exists (`CallEffect::arg_range`); today it is
  announced by `assume`s (`expr::args::announce_arg_range`). **Partly open**: the ConstantRange
  attribute is already built through `llvm-sys` in
  `crates/3-codegen/axle_codegen_llvm_kernel/src/annotate/attributes/value_range.rs` and applied to parameters
  and returns; what is missing is the call-site form.
- **`!range` on an enum tag.** An enum loads like the full struct and the tag comes out by
  `extractvalue`; LLVM accepts `!range` only on a `load` / `call` / `invoke`. The tag would have
  to be loaded by a dedicated `struct_gep` + `load`.

**Deliberately not emitted, and why.** Scoped `!alias.scope` / `!noalias` and
`!llvm.loop.parallel_accesses` (no disjointness or dependence analysis: a false assertion is the
worst miscompile in the catalogue); `hot` (no writer); `!callees` (requires a proven complete set
of callees).

**Where.** `crates/0-base/axle_hir/src/expr/calls/call_effect.rs` (`CallEffect::arg_range`);
`crates/3-codegen/axle_codegen_lowering/src/expr/args.rs`;
`crates/3-codegen/axle_codegen_llvm_kernel/` (ConstantRange primitive).

**Docs.** `docs/internal/codegen/optimization/attrs-fn.md`,
`docs/internal/codegen/optimization/metadata.md` (`!range`, section « Limits / Uncabled »).

**Missing fact.** For `range`: nothing on the sema side (the fact exists). For the enum
`!range`: no fact, a representation.

**What blocks.** A ConstantRange attribute primitive in inkwell / llvm-sys (on the kernel and
llvm-sys side); a form of loading the tag.

**Guard.** An IR test per attribute (`range` on a call's argument, `!range` on the tag) that
fails without the emission.

**Depends on.** §6.3, §6.5 (enum).

---

### 6.3 LLVM metadata — `!dereferenceable` and noalias scopes 🔴

**Cost** 🔴 (array loads in loops).

**The fact.** `!align` is set on each `typed_load` of a pointer value; `!dereferenceable` on
the class field loads. The residue is the indexing element load of arrays and the parameter
dereference, which have no `!dereferenceable`. The `!alias.scope` / `!noalias` scopes on the
distinct results of `calloc` / `arena_alloc` would allow vectorising a loop over independent
buffers without a runtime check.

**Where.** `crates/3-codegen/axle_codegen_lowering/src/optimization/metadata/`
(`dereferenceable_md.rs`); `crates/3-codegen/axle_codegen_lowering/src/mem/field.rs`
(`attach_dereferenceable`, field loads); `…/metadata/tbaa/`.

**Docs.** `docs/internal/codegen/optimization/metadata.md`.

**Missing fact.** For `!dereferenceable`: the size of the pointee at the indexing site (sema
knows it through the count). For the scopes: a per-pointer alias oracle, which does not exist
(intra-function provenance is absent).

**What blocks.** For the scopes: a false alias assertion is a miscompile that `module.verify`
does not see. The `noalias` subset on return (ownership property) is delivered; the scoped
version awaits the oracle.

**Guard.** An IR test on the indexing loads (`!dereferenceable` present); for the scopes, a
sample of two buffers whose loop vectorises.

**Depends on.** §6.2, §272.

---

### 6.2 Sema → HIR: shape decisions left in codegen 🟢

**Cost** 🟢 (the residue has no second writer today).

**The fact.** The contract "sema decides, codegen transcribes" holds for the divergent facts
(`nonnull`, vectorisation, `tail_position`). The per-callee facts (`purity`, `termination`,
`arena_usage`, `throws`) are program tables. The residue — leaf TBAA, pointer alignment,
Bool/Char range — is a total function of the type: nothing diverges today. The per-field TBAA
of a struct is already codegen-local (`tbaa/plan.rs`), keyed on the module and the declared
name, never on `TypeId`.

**Where.** `crates/3-codegen/axle_codegen_lowering/src/optimization/metadata/tbaa/plan.rs`.

**Docs.** `docs/internal/codegen/optimization/metadata.md` (section `!tbaa`, « Struct-path
fields »); `docs/internal/sema/analyses/lowering-stamps.md`.

**Missing fact.** An aliasing fact stamped by sema, which would become the condition of §6.3
(scopes).

**What blocks.** §6.3 (alias oracle). Nothing else to do while the residue is a function of
the type.

**Guard.** The non-regression test on the uniqueness of TBAA nodes per name
(`check_no_local_id_in_metadata_label.sh`).

---

### 470. An access `get(i) ?? d` on a collection keeps its bound since `size()` is `i64` 🟡

**Cost** 🟡 (each hot read of an `ArrayList` / `HashMap`: the length read, a comparison, its
branch and the ternary it opens).

**The fact.** `h.get(0) ?? 0` came out as `load ptr; load i64` — the call folded onto the read,
its bound proven by the relational domain. Since the positions and `size()` are `i64`, the
ceiling read through the accessor is `i64::MAX` and the proof no longer closes: the module
emits the `len` field, the comparison and the `ifx.then` / `ifx.merge` blocks of a `??`.

The same source, two compilers: v0.18.3 gives `dijkstra_heap` O1 376 / O2 424 (the floor) and
**no** `ifx.then` block; HEAD gives 478 / 490 and **32** blocks. `sort_int` O1 goes from 306 to 329. The traps do not move (8 / 6 and 3 / 2): it is extra emitted code, not a proof of
correctness lost.

**What is done.** `e18d09414` bounds the `size()` of a stdlib class by
`STDLIB_CONTAINER_SIZE_MAX`, which reopens the product path `2*i+1`; `sort_int` O2 came back down
from 411 to 369. Simple index reads (`get(0)`, `get(n)`, `get(smallest)`) remain guarded.

**Where.** `crates/2-sema/axle_sema_passes/src/hir_analyses/bounds/` (accessor fallback, relational
relay) and its container ceiling.

**Repro.** `tests/bench/graphs/dijkstra_heap/dijkstra_heap.axle` at `-O 1`: 32 `ifx.then`,
478 instructions; the same file compiled by v0.18.3 gives 0 and 376.

**Guard.** The two lines of the IR floor (`ir_floor_table.rs`) carry the current figures; when
the proof returns, the 5 % ratchet forces them down.

**Severity** : 🟡 (the program stays correct; it is extra code on a hot path).

## IR audit: voxel and the benchmark corpus

Survey of the `.ll` of voxel at `-O0`…`-O3`, then of the 49 benchmarks of `tests/bench/`
at the four levels (IR text, `opt -passes='print<loops>'`, `loop-vectorize` remarks).
Nothing is timed here: these are findings of shape, to be measured before paying. The method
is the entry §307 of [`tooling.md`](tooling.md). Each entry says what holds the correction in place.

### 308. A field of `self` read through a raw pointer is reloaded at each iteration 🔴

**Cost** 🔴 (voxel: the per-pixel loop of `Bloom.compositeRows` rereads three fields of `self`
per iteration).

**The fact.** A raw-pointer access (`Mem::`, an `i64` converted to `ptr`) is emitted without
`!tbaa` and at `align 1`: it is the remedy for the byte-punning miscompile
(`codegen/optimization/metadata.md` §« When an access may carry a tag »). Any store of this form
in a loop can therefore alias any load: LLVM no longer hoists the loads at an invariant address
and no longer derives the array bounds. At `-O3` on voxel, stores without TBAA are the majority,
a large share of the inner loops carry one, and `CantIdentifyArrayBounds` comes back dozens of
times in the vectoriser's remarks.

**Where.** `axle_codegen_lowering/src/read/` (verdict `AliasTag`), `hir_analyses::layout::access_bytes`
(source of the verdict), `docs/internal/sema/analyses/lowering-stamps/abi.md` §`access_bytes`.

**Missing fact.** A proof that the raw pointer does not touch the fields of `self` of a live
object: either an alias scope per buffer (`!alias.scope` / `!noalias`, see §6.3), or the
sema-side hoisting of a field not written in the loop (read once before it).

**Sema-side hoisting does not hold on its own.** Hoisting a field "not written in the loop" is
sound only if no raw store of the loop can reach it; yet the verdict of a raw pointer is
`Reinterpreted`, so the only possible proof is « the loop contains no raw store ». A loop without
a raw store is already hoisted by LLVM (the loads keep their `!tbaa`): the proof only fires where
it serves no purpose, and never where the cost exists. The lever remains the per-buffer alias scope.

**What blocks.** The verdict « asserts nothing » is what makes the punning correct; adding an
alias scope to it requires knowing that two buffers are disjoint, which neither sema nor the
language says. Never re-tag a raw access: the failure is a silent miscompile.

**What is established on the voxel case.** In `Bloom.compositeRows`
(`src/engine/render/cpu/bloom.axle`), the base of the store is `frame.pixels`, an `i64` received
in a `BloomFrame` passed by value to a `spawn`; it comes from the buffer of the windowing API, not
from an allocation of the program. No fresh provenance is therefore present in the function nor in
its direct caller, and nothing in the language forbids this integer from equalling the address of
a field of `self`. A per-buffer alias scope would be sound only for a pointer whose allocation sema
sees (`new T[n]`, local array) up to the access, without passing through a stored or transmitted
`i64`; this path does not exist in the measured loops, where the buffer goes through a field or a
parameter. The real lever is a pointer type that carries the provenance (§272), not one more fact
on the `i64`.

**Guard.** A sample: a loop that writes via `ptr<i32>` into a local `i32[]` while reading a field
of `self`, whose IR has only one load of the field, before the loop. The contrast test of
`raw_pointer_access_ir` must stay red without the original remedy.

**Depends on.** §272, §6.3, §6.8.

---

### 309. An exit to `axle_panic_*` is enough to remove a loop from the vectoriser 🔴

**Cost** 🔴 (the largest gap between « vectorisable by construction » and « vectorised »).

**The fact.** A `for … of` loop with a checked index keeps a branch to `axle_panic_oob`. LLVM 21
refuses these loops: `TooManyUncountableEarlyExits`, `UnsupportedUncountableLoop`,
`EarlyExitNotLatchPredecessor`, `PotentiallyFaultingEarlyExitLoop`. On voxel, close to a third of
the inner loops have such an exit and only a dozen are vectorised. In the corpus, short loops
(`arraylist_intensive`, `sort_int`, `euler20/21/23/31`, `int_format`, `strmap`, `dijkstra`) hold up
only through a guard.

**Where.** `hir_analyses/bounds/` (proof), `hir_analyses/loops/loop_unroll/` (loop decision),
`hir_analyses/loops/loop_bounds_hoist/` (the hoisted precondition).

**What already exists.** `loop_bounds_hoist` hoists a guard in front of the loop: for an affine
index on the counters of a counted loop, it places **one** `HirBoundsPrecheck` in the preamble and
passes the guards of the body to `Elided` (`docs/internal/sema/analyses/value-range.md` §« Complement »).
This is not versioning: a precheck that fails traps before the loop, there is no fallback version.
It applies only to a counted loop whose user calls are all stable (see below), whose bound and array
are invariant (the refusals are logged by `loop_declined`: `LoopContainsCall`,
`BoundNotLoopInvariant`, …). The table `ir_floor_table.rs` shows the result on `euler31` (a single
trap at `-O2`).

**Measurement on `dijkstra_heap` (release `81948c6`, `-O3`).** The `heap_push` sift-up loop carries
two pairs `shl i64 %x, 32` / `ashr exact 29` per round (parent and current), and `heap_pop` four.
With the fact "index in `[0, 2^31)`" they would reduce to a `shl 3`; that is one extra instruction
per access in a loop of dependent comparisons, and the most probable cause of the remaining gap with
Rust and C++ on this bench.

**Census (voxel, `-O3`, `--emit=decisions`).** 392 verdicts of `loop_bounds_hoist` before the fix
for methods: 14 hoisted, 342 refused by `LoopContainsCall` (« a call that may free or reallocate the
array »), 23 by `NoUpperRelation`, 8 by a call of the task runtime, 2 by a constructor, 2 by
`BoundNotLoopInvariant`. In the sources, 277 of the 335 innermost `for … of` loops contain a call:
aggregate factories (`ivec3`, `vec3`, `make`), raw-buffer accessors (`putWordOf`, `wordOf`,
`floatOf`, `dwordAt`) and class methods (`worldGet`, `update`, `put`, `columnHeight`, `setVoxel`…).
The dominant cause is the refusal per call, not the shape of the loop nor the bound.

**Done.** The gate judged a method call always mobile: a `Method` target has no referenceable
`FunctionId`, so there is no purity buffer to read. A class method resolves statically (no vtable);
`scan.rs` now resolves it to its body and reads the same buffer as a free function
(`ProgramFacts::callee_of`). Guards: `loop_hoist_method_call.axle` against
`loop_hoist_method_call_writes_keeps_guard.axle`, read by `loop_hoist_method_call_ir.rs`.

**Measured effect on voxel before the stable-callee verdict: none.** After the method fix, 350
`LoopContainsCall` verdicts (14 hoisted) and `axle_panic_oob` remains at 784 at `-O3`. The called
bodies are not flat: `ChunkManager.columnHeight` has an `if` and calls methods of `RingView`, so
the purity buffer classes it `Unknown`.

**Done (stable callee verdict).** The purity buffer serves LLVM's `memory(...)` attributes and
cannot absorb a body that writes or that may abort; the loop gate needs a weaker property. It
therefore derives it itself (`loops/loop_bounds_hoist/stable_callees.rs`, neither a field of
`PurityInfo`, nor a schema bump, nor a row in the pass table): a callee is stable if it returns or
aborts (`will_return`), lets no exception out, does not use the arena, passes the region scan as a
body (no release, no destructor, no constructor, no pointer write, no call that does not name a
body), stores only scalars into a field of a class object or an array element, and calls only stable
callees (smallest fixed point: a cycle never enters). The fields it writes, transitively, join the
writes of the loop: a bound or index that reads them loses its invariance. The argument is in
`docs/internal/sema/analyses/effects/stable-callees.md`. Guards: the unit tests
of `stable_callees` and `callee_stores`, `crates/2-sema/axle_sema/tests/pipeline/loop_hoist_purity.rs`, the pair
`loop_hoist_callee_stores.axle` / `loop_hoist_method_call_writes_keeps_guard.axle` read by
`loop_hoist_method_call_ir.rs`.

**Remaining work.** (2) A callee that contains a loop does not have `will_return`; it needs a proof
that the counted loop terminates. (3) A non-scalar store (a struct, a string) is refused. (4) A
raw-buffer accessor (`Mem::putDword`) may write into an array's header and remains refused. (5)
Factories that allocate (`new X()`) are a constructor and remain refused. Versioning is worth it only
for a body with effects before the trap. An assume does not remove the branch at `-O1` (§304) and,
at `-O3`, removes it only sometimes (§317).

**Measured effect on voxel (`-O3`, after the stable-callee verdict).** The `loop_bounds_hoist`
verdicts go from 350 `LoopContainsCall` to 288, and from 14 hoisted loops to 18 (`NoUpperRelation`:
23 → 40, `BoundNotLoopInvariant`: 2 → 6, refusals that until then took the place of the first). The
`axle_panic_oob` calls go from 784 to 694, of which part comes from §306 (the 86 guards against `289`
disappear). The largest drops: `TerrainGen.genVoxels` 29 → 0, `Spawn.find` 20 → 6,
`LightFlood.floodRemove` 13 → 1, `LightFlood.floodAdd` 18 → 7. The remaining traps are read off the
module: 90 against `9469952` (the local voxel index) and 508 against a dynamic length.

**Guard.** A `compile_pass` of `for (i of 0..n) c[i] = a[i] + b[i]` over arrays of dynamic length,
whose `-O3` IR contains `<4 x i32>` and no `axle_panic_oob` in the vector loop; to be seen red today.

**Measurement (a voxel game, 2026-11-12).** `--emit decisions` at `-O 3` (dev compiler `cc52237`) on the
voxel game: `loop_bounds_hoist` returns 725 `HoistedPrecheck`, 1 280
`LoopContainsCall`, 692 `NoUpperRelation`, 52 `BoundNotLoopInvariant`; `auto_vectorize` returns 60
`LoopInvariantVerified` against 2 162 `LoopShapeNotVectorisable`. In the display blurs
(`pkBlurAcross`, `pkBlurDown`), the per-pixel body
keeps 15 traps (five taps across three channels, the abscissa of each tap going through a `clamp`)
and no vector instruction; `pkFoldRows` keeps six. These bodies have no call: only the guards keep
them out of the vectoriser.

**Depends on.** §304, §6.8, §306.

---

### 310. `default<O3>` is not at a fixed point: a second pass still folds guards 🟡

**Cost** 🟡 (remaining index guards and dead code on a few programs; the execution gain of a second
pass is not measured).

**The fact.** Re-running `default<O3>` on the `-O3` output still moves the module. The part that
touched vectorisation is settled: `-O3` now adds `function(loop-vectorize,instcombine,simplifycfg)`
to its spec (`OptLevel::pass_pipeline_tail`, `codegen/optimization/overview.md`). What remains is the
« folding » part:

| module `-O3` (corpus `tests/bench/` + voxel) | instructions | vectorised bodies | `axle_panic_oob` traps |
|---|---|---|---|
| spec alone | 125 327 | 50 | 857 |
| + vectoriser tail (delivered) | 126 093 (+0.6 %) | 87 | 855 |
| + second full `default<O3>` | 130 389 (+4.0 %) | 86 | 863 |

Voxel alone (raw `-O3` module): 102 099 instructions and 5 vectorised bodies for the spec alone;
103 368 and 42 with the tail; 107 954 and 42 with a second full pass, that is +5.7 % in size and +49 %
in pipeline time (the tail: +3 %). A wider cleanup tail (`instcombine`, `indvars`, `simplifycfg` before
the vectoriser) vectorises nothing more than the delivered tail.

**What a second full pass gains and loses.** `dijkstra_heap` loses a fifth of its instructions and two
index traps, `euler31` its guard `ways[amount - coin]`, `crew_fanout` a tenth; but `voxel`, `euler10`
and `wake_hops` grow by 3 to 7 %, and the pipeline time rises by half on voxel. No short tail recovers
the guards without the full pass.

**Where.** `OptLevel::pass_pipeline_spec` / `pass_pipeline_tail`
(`crates/3-codegen/axle_codegen_lowering/src/opt_level.rs`), executed by
`axle_codegen_llvm_kernel/src/machine/passes.rs` (`PassPipeline::tail`).

**Missing fact.** The execution time (`axle bench`) of the delivered tail on the corpus, and of
the second full pass where it folds guards: without it, the second pass is just one more knob. To
reproduce it without code: emit `--emit=llvm-raw` at `-O3`, then
`opt -passes='default<O3>,default<O3>'`.

**Guard.** `rect_fill_revectorised_ir` (tail); the table above for the rest.

**Depends on.** §6.8, §309.

---

### 312. `floorToInt() as i32` pays a 64-bit saturating conversion followed by a truncation 🟡

**Cost** 🟡 (each pixel conversion: `fptosi.sat.i64` then `trunc`).

**The fact.** `floorToInt`, `truncToInt`, `ceilToInt` and `round` return `i64` and go through
`llvm.fptosi.sat.i64` (`stdlib/numeric.md`). On voxel, almost all the `fptosi.sat.i64` are
immediately truncated to `i32`. The 64-bit saturation then the narrowing also prevent the
vectorisation of several pixel loops.

**Where.** `stdlib/numeric/math.axle` (`__floorToInt` & co), `axle_codegen_lowering/src/expr/casts`.

**Missing fact.** A direct `f64 → i32` form. This is **not** an identity: saturating at 32 bits
and truncating the value saturated at 64 bits differ outside `[-2^31, 2^31)`. A language decision
is needed: an explicit `floorToInt32()`, or a narrowing defined as saturating.

**What blocks.** The current semantics is observable for magnitudes outside `i32`; changing the
lowering without changing the semantics is a miscompile.

**Guard.** A sample that fixes the value of `1e12.floorToInt() as i32`, green before and after
the decision.

**Measurement (a voxel game, 2026-11-12).** For lack of an `f32 → i32` floor, the game writes it by
hand, four times under four names (`tFloor`, `fFloor`, `bFloor`, `lnFloor`:
`let i = v as i32; if ((i as f32) > v) { return i - 1; } return i;`). Each site gives
`fptosi.sat.i32.f32`, `sitofp`, `fcmp olt`, `sext`, `add`: three at the entry of `Tracer.trace`,
three per box step, three in `Bake.sample`, two in `SkyGrid.look`. The baseline target
(`x86-64-v2`) has `roundss`: a `llvm.floor` followed by an `fptosi` would make two instructions.
The 64-bit variant of this entry is on the same path: `sinD`, `cosD` and `lightExp2` of the game
reduce their argument by `llvm.round.f64` then `fptosi.sat.i64.f64` (64 `llvm.round.f64` and
95 `fptosi.sat.i64.f64` in the module at `-O 3`).

**Depends on.** §5.7 (`optimisations.md`).

---

### 315. `i32` indexing by an `i64` costs `shl 32` / `ashr` before the `gep` 🟢

**Cost** 🟢 (visible in each `heap_push` / `heap_pop` of `dijkstra_heap`, and in 16 sites of voxel).

**The fact.** `h.get(i as i32)` with `i: i64` narrows then re-extends the index. Without `nsw` on
the narrowing LLVM does not fold the pair. `width_stamp`
(`sema/analyses/relational/dataflow.md` §« Width stamping ») proves it only for an index tied to
the size of the container.

**Where.** `axle_codegen_lowering/src/expr/casts`, `relational::dataflow::width_stamp`,
`hir_analyses/bounds/range/carry.rs` (`narrowing_fit`).

**What already exists.** The "interval" half is done: `range` writes `NarrowingFit::SignedValue`
(reason `OperandIntervalFitsTarget`) on any narrowing whose operand fits within the window of the
target, at each site where it evaluates the `Cast`, not only at the guard sites. The write goes
through the door `HirCastExpr::settle_value_fit`; `width_stamp` only raises the stamp through
`HirCastExpr::refine_width_fit`.

**Census (voxel, `-O3`, `shl i64 %x, 32` followed by `ashr exact`).** Sixteen sites, none provable
with what the domain knows:

- nine come from a `fptosi.sat.i64` (`floorToInt()` & co, then `as i32`) in `drawSky`,
  `Selection.selEdge`, `plantTorch`, `runFrameCheck`: the truncation is real beyond `2^31` and
  the interval domain has no floats. This is the subject of §312, not a lack of interval;
- four are the quotient of an `i64` by a constant (`runPhysicsCheck`), whose dividend is
  `base + counter` with an unbounded `i64` `base`;
- three are an `i64` sum (`scanShell`, `GpuBackend.draw`) one term of which is an `i64` without
  an upper bound.

In `heap_push` / `heap_pop` the operands (`size`, `size - 1`, `i`, `l = 2*i + 1`) are likewise
`i64`s with no upper bound: `size` is a parameter and `hsize` a loop counter that the domain widens
to `+inf`. Narrowing there really truncates beyond `2^31`, so an `nsw` would be false.

**Missing fact.** A bound on the operand: the relation to `h.size()` (the relation
`size < h.size()` holds only in one branch of the `if` of `heap_push`), a ceiling on `size` coming
from the callers (`nonneg_params` carries only the sign and a bound that the call site proves), or
a bound on the `base` of the voxel sums.

**What blocks.** A proof that the index stays under `2^31`, which neither `range` nor `size_ctx`
obtains on these functions. Do not stamp `SignedValue` without it.

**Guard.** `dijkstra_heap` at `-O3`: no more `shl i64 %x, 32` in `heap_push`.

---

### 316. Aggregates passed by value multiply the `extractvalue`s and the SLP noise 🟡

**Cost** 🟡 (voxel rasteriser: `rasterTriTex` receives five structures by value).

**The fact.** A structure passed by value arrives as a first-class aggregate parameter, and the
`internal fastcc` function cannot receive it otherwise. `rasterTriTex` takes six aggregates
(`FrameBuf`, `RasterTri`, `MipAtlas`, `Gamma`, `FogTable`, `Band`): 52 `extractvalue` in a body of
711 lines, of which SROA turns into `.fca.N.extract`s. These are not instructions that cost at run
time; they are the scalars that the prologue separates, and that SLP then regroups into
`insertelement` / `shufflevector`. `bilinearLin` returns a `{double,double,double}` and is not
inlined into the pixel loop.

**Where.** `axle_codegen_lowering/src/functions/declare.rs` (parameters), `abi_resolver.rs`, §6.5.

**Missing fact.** A sema fact « aggregate parameter never written, and original not modified during
the call », set on `HirParameter`, then passing by `noalias readonly` pointer. None of this exists:
`HirParameter` carries no write fact, and establishing it requires an interprocedural analysis (the
callee can reach the original through a field, a `Shared`, another argument).

**What blocks.** `OwnershipKind::Borrowed` is not "read-only" (the doc says so but nothing enforces
it): never stamp `readonly` from `Borrowed`. An aggregate parameter is a copy; passing it by pointer
is sound only if neither the callee writes it nor the caller modifies the original during the call.
The sema fact is therefore needed, then an ABI change on each body, each direct call site, each
indirect call (function value, trait method, `spawn` thunk, FFI callback): a function whose address
is taken must keep the old convention. Nothing small, so nothing is committed halfway.

**Guard.** An IR test: the function with five structures no longer has an `extractvalue` in its
prologue.

**Measurement (a voxel game, 2026-11-12).** `-O 3`, dev compiler (`9dff274`). `Tracer.trace` returns
a `Hit` of sixteen fields including a `Vec3` (`{ float, i32, i32, i32, i32, float, float, float,
i32, i32, i32, i32, float, i32, %T.Vec3, i1 }`): 112 `insertvalue` in its body, 31 `extractvalue` in
`PixelWorker.plain`, which immediately stores it into a field. `radianceOf`, which receives this
`Hit` and two `Vec3` by value, carries 224 `extractvalue` and 225 `insertvalue` for 1 585 lines.
`faceShare` passes the same `Hit` by value to `pointLight` at eleven call sites. None of these
calls is inlined. What this costs in machine instructions (return through hidden memory, arguments
on the stack) has not been measured; the `hit_record` bench of the section dated 2026-11-11 says
the return alone is not a cost.

**Depends on.** §6.5.

---

### 317. IR noise nobody reads: `fadd contract x, 0.0`, `llvm.assume` at `-O3`, `vectorize.enable=false` at `-O1` 🟢

**Cost** 🟢 (module size and pipeline time; no run-time effect measured).

**The fact.**

1. `fadd contract double %x, 0.0` remains: only `contract` is set, not `nsz`, and `x + 0.0` folds
   only with `nsz`.
2. `llvm.assume`: 152 sites at `-O3` against 10 at `-O2` on voxel.
3. At `-O1`, many loops carry `llvm.loop.vectorize.enable=false` although the `-O1` spec does not
   run the vectoriser.

**Where.** `axle_codegen_lowering/src/optimization/metadata/` (fast-math flags), `axle_codegen_lowering/src/expr/args.rs`
(`announce_arg_range`), `loop_unroll` (`NoVectorize`).

**Missing fact.** (1) Settle whether `nsz` is sound for Axle's floating-point semantics
(`-0.0 + 0.0` changes sign).

**Established for (2).** Axle does not emit these `assume`s: the raw `-O3` module carries only
integer `assume`s (`idx.nonneg`, `idx.upper_bound`). These are 144 `icmp ne ptr %x, null` +
`llvm.assume` that SROA and `mem2reg` manufacture from our `!nonnull` on pointer loads
(`convertMetadataToAssumes`), which the inliner and unrolling then duplicate; `-O2` consumes them,
`-O3` keeps them. `assume_utility` applies only to the integer bounds of arguments, so it cannot
filter them. Removing them at the cost of `!nonnull` would lose the fact that serves the nullity
guards downstream: nothing to do on the Axle side.

**Established for (3).** A single `vectorize.enable=false` metadata is shared by all the loops
concerned; it encodes sema's `NoVectorize` verdict. At `-O1` it is inert, but `--emit=llvm` /
`--emit=bitcode` produced at `-O1` can be fed back into an `opt` at `-O3`, which must read it:
removing it from the text only gains text and loses that verdict. Left in place.

**What blocks.** (1) A language decision on the sign of zero.

**Guard.** (1) A sample that fixes `(-0.0) + 0.0`.

**Measurement (a voxel game, 2026-11-12).** For (1), the line « no run-time effect measured » does not
hold on this program: 49 `fadd contract x, 0.0` in the module at `-O 3` (`9dff274`), of which seven
in the body of the per-pixel loop of `Frame.fill`, executed as soon as the first corner
contributes. They come from the accumulator `var sum : Vec3 = Vec3::zero(); … sum = sum.plus(v.scale(w));`
of `LumenSparse.blendNear`: the first corner adds to zero, on the dependency chain of the result.
A C compiler without `-fno-signed-zeros` keeps the same addition; so this is a gap only with
respect to the `nsz` decision.

**Depends on.** §304.

---

### 319. `main` frees just before `__axle_exit(0)` 🟢

**Cost** 🟢 (`dijkstra_heap`: several tens of MB released by `__dtor`, `free` and `huge_free`,
useless just before the process exits).

**The fact.** The teardown at the end of `main` runs while the process is about to exit.
Destructors with side effects (file, socket) must run; pure releases (`free`, `munmap`) need not.

**Where.** `drop_insertion` (placement), `hir_passes/memory/`.

**Missing fact.** A stamp « pure release: it only returns memory » on the drop node, read by the
teardown at the end of `main` to omit it.

**What blocks.** Distinguishing, from the `__dtor`, a destructor with no effect from a destructor
with an effect, and not breaking the leak detector of `--alloc-stats`, which relies on these
releases.

**What is established.** The exits of `main` (fall-through of the body and `return`) all go through
`emit_valued_terminator` (`axle_codegen_lowering/src/exit/clean.rs`), which calls `__axle_exit`: a pure memory
release placed on these edges is dead. The workstream has four parts, none small: (1) a purity
verdict per class (no explicit `drop()` in the chain, owned fields = arrays, strings, pure classes;
no `Shared<T>` or `Weak<T>`), to be stamped by a sema analysis; (2) a fact on the releasing nodes of
`main` (`Free`, `FreeArray`, `StringFree`, `DropArray`, `DropOwnedObject` of a pure class) at the tail
of a block or just before a `Return`, written after the last pass that rewrites nodes (stable ids);
(3) the read on the codegen side, which must also read the `--alloc-stats` option to keep the
releases (the `ALLOC_BALANCED` samples count on them); (4) a serialisable field, hence a bump of
`CURRENT_SCHEMA_VERSION`. None of this is in place: the workstream crosses sema, `axle_hir`, codegen
and the CLI option, and is verified only by compiling and running the corpus. A `defer` between two
releases cuts the contiguous tail: only the tail after the last `defer` is eligible.

**Guard.** An IR test: the `main` of a program without a side-effecting destructor no longer has a
`free` before `__axle_exit`.

**Depends on.** §95.

---

### 322. TBAA gives the same leaf to an array element and to a field of the same type: the field is reloaded after each element store 🟡

**Cost** 🟡 (a load of `len` per `ArrayList.add`, and the `nuw nsw` flag lost on the `len + 1`;
invisible on `arraylist_intensive`, whose loop follows the latency of the LCG, but the shape is that
of every `list.add(…)` and every `counter++` after an element store).

**The fact.** At `-O2`/`-O3`, the `add` loop contains `store <element>` then `load len` (`!tbaa` of
the field) then `add len, 1` without `nuw nsw`. The tag of an element is `{axle_i64, axle_i64, 0}`;
that of the field is `{ArrayList, axle_i64, 8}`: the access type is the same leaf, so LLVM must
assume the element store can overwrite `len` (« containment », intended so that a field stays
aliasable with a simple scalar). The same raw IR re-run through `opt -passes='default<O3>'` with a
distinct type `axle_elem_i64` for elements loses the load and gains `nuw nsw`; a second
`default<O3>` on the current module changes nothing there, so this is not §310.

**Where.** `crates/0-base/axle_hir_core/src/ty/memory/alias.rs` (`AliasClass`, `alias_class`);
`crates/3-codegen/axle_codegen_lowering/src/optimization/metadata/tbaa/{class,tree}.rs`
(`leaf_label`, `attach_load`, `attach_store`, `attach_lane_access`, `attach_byte_buffer_word`);
`crates/0-base/axle_common/src/abi/llvm_md.rs` (the leaf names); `axle_codegen_lowering/src/ctx/llvm_helpers.rs`
(`load_with`, `store_with`); `mem/index/read.rs` and `assignment/{assign,inc_dec}.rs` (the element
sites); `vector_builtins/memory.rs` and `builtins/word.rs`, which must keep the same label as a
`buf[i]`.

**Docs.** `docs/internal/codegen/optimization/metadata.md` (« Struct-path fields »: the shared scalar
leaf is presented there as a property).

**Repro.** `--emit=llvm-raw -O 3` on `arraylist_intensive`, then `opt -passes='default<O3>' -S`
before and after replacing the node `!{!"axle_i64", !root}` of the element tag by a node
`axle_elem_i64` (the modified `.ll` re-reads without other editing).

**Missing fact.** A leaf for elements, disjoint from the leaf of fields and named scalars, for the
`FromType` accesses to a dynamic-array element alone; raw-pointer accesses stay untagged, which is
what makes the separation sound.

**What blocks.** A soundness proof: no path of the language must reach a field through a typed
element (an inline `struct` in an array keeps the field tag; an element of an inline `T[N]` stays
`Unknown`). The existing guards (`lane_access_alias_tag_ir`, `word_access_tbaa_ir`,
`tbaa_tagless_class_ir`, `raw_pointer_access_ir`) must stay green.

**Guard.** An IR test that counts the `load`s of `len` in the `add` loop of `arraylist_intensive` at
`-O3` (zero after the store), with, as counter-check, an array reached through `ptr<T>` that keeps
the reload.

**Measurement (a voxel game, 2026-11-12).** `-O 3`, dev compiler (`9dff274`). Two sites on the ray and
pixel path. In `Tracer.resolve`, `self.view.colTop[slot]` is read, compared, then reread just after
the store of an `i32` field of `self`:

```llvm
  %idx.load59 = load i32, ptr %idx58, align 4, !tbaa !29, !noundef !8
  …
  store i32 5, ptr %lv.f.1263, align 4, !tbaa !1947      ; self.cCls
  %idx.load74 = load i32, ptr %idx58, align 4, !tbaa !29, !noundef !8
```

In the per-pixel loop of `Frame.fill`, which writes `self.sid[i]` (an `i32[]`), the bound `self.w`
is reloaded at the foot of each round, and `self.sparse.stride`, `gw`, `gh` and `w` at the head: the
divisor of the pixel's integer divisions (four `srem` and two `sdiv` in the IR) is therefore never
invariant, and those that depend only on the row do not leave the inner loop. The non-inlined calls
of the same loop would suffice to force these reloads; the part specific to TBAA has not been isolated.

**Depends on.** §6.2 (the TBAA is already listed there as a residual codegen decision).

---

### 323. The default level, `-O1`, leaves 1.1× to 2.7× on the table for numeric code 🟡

**Cost** 🟡 (a policy decision, not a pass defect).

**The fact.** On the LLVM side, the default level runs neither LICM, nor the vectorizer, nor loop unrolling: `always-inline,inline,mem2reg,sroa,early-cse,simplifycfg` (sema's HIR transforms do run from `-O1`). On the corpus, the gap between `-O1` and `-O3` at run time (median of five runs, `axle bench` without `-O`):
`euler1` 2.68×, `nucleotides` 1.76×, `licm_hoist` 1.72×, `euler14` 1.62×, `euler23` 1.28×,
`euler21` 1.25×, `euler31` 1.20×, `euler3`/`7`/`12`/`27` 1.13–1.14×, `shared_rc_micro` 1.12×.
The benchmarks with hash tables and strings are under 10 % (the work is in the compiled stdlib and in the HIR). The compile-time overhead of `-O3` over `-O0` is 6 to 15 ms on a short program and 30 to 70 ms on a hash program.
In the other direction, `-O1` beats `-O3` on `euler9` (6 %).

**Where.** `OptLevel::pass_pipeline_spec` (`crates/3-codegen/axle_codegen_lowering/src/opt_level.rs`),
`docs/internal/codegen/optimization/overview.md` (table of levels).

**Docs.** `docs/public/toolchain/cli.md` (§ `-O`).

**Missing fact.** A policy: `-O1` is the reference level for the IR guards (the optimization guide and the CHANGELOG 0.8.6 say so), but nothing says what this choice costs the numeric code of a user. Three options: default to `-O2` (same spec as `-O3` without the vectorizer tail);
add `licm` and `loop-rotate` to the `-O1` spec; or keep `-O1` and state it at the top of
`docs/public/toolchain/cli.md`.

**What blocks.** A decision, and the measurement of the compile time on large projects before moving the default.

**Guard.** `axle bench` on `euler1`, `nucleotides`, `licm_hoist`: the published `-O1` / `-O3` report does not exceed the chosen threshold.

**Depends on.** §304, §310.

---

### 324. `f64x8.fma` (and any form without a runtime kernel) becomes eight libm `fma` calls at the base target 🟡

**Cost** 🟡 (`simd_sort`: ≈ 10 %; a cliff on a CPU without FMA, where libm's `fma` is software).

**The fact.** `RuntimeKernel::of` only covers `f32x4`, `f32x8`, `f64x2`, `f64x4`. Any other shape, `f64x8` included, emits `llvm.fma.v8f64`. The default target is `x86-64-v2`, without FMA3: `llc -O3` on the module of `simd_sort` produces **eight `callq fma` per
chunk**, that is one million libm calls for 131,072 chunks. With `--target-features +fma`, zero calls and `vfmadd` instructions; the time goes from 9.8 to 8.9 ms here (the gap is small because this CPU has FMA). The bench comment says « lowers inline as
`llvm.fma.v8f64`, single-rounded », which is true of the IR and false of the executable.

**Where.** `crates/3-codegen/axle_codegen_lowering/src/vector_builtins/runtime_kernel.rs`
(`RuntimeKernel::of`, `RuntimeKernel::for_fma`) and `…/fma.rs` (`lower_fma`, `emit_llvm_fma`);
`crates/4-runtime/axle_runtime/src/simd_dispatch/fma.rs` (`define_fma_shape!`).

**Docs.** `docs/internal/simd/cpu-dispatch.md` (§ "FMA dispatch"),
`docs/public/vectorisation/simd-cpu-dispatch.md` ("Which shapes are dispatched").

**Repro.** `axle build tests/bench/simd/simd_sort/simd_sort.axle -O 3 --emit=llvm`, then `llc -O3` on the `.ll`: `grep -c "callq.*fma"`.

**Missing fact.** Code compiled for the target, on the default target: only function multiversioning (§330) gives an inline `vfmadd` without requiring a target that has FMA.

**What blocks.** §330. The option "wide shapes as two calls to the `f64x4` kernel" was measured and rejected (below).

**Guard.** `simd_sort` with `llc` shows no `callq fma` on the default target, once §330 is delivered.

**Depends on.** §330.

**Measurement (rules out the two-kernel option).** 50 million `f64x8.fma`, `-O3`, default target: 370 ms (eight libm `fma` calls per step, ≈ 0.9 ns each, because the host's libm uses the hardware instruction). The same work written as two `f64x4.fma` per step, that is two calls to the dispatched kernel, takes 531 ms: a trampoline call costs ≈ 5.3 ns (three spills, an indirect call, a reload). With `--target-cpu x86-64-v3` the same loop runs in 40 ms. The wide shape via two kernels is therefore slower than the current state and is not applied. The base kernel is merged (§331 corrected), which keeps any result identical from one CPU to another; the gain is only reachable through code compiled for the target, that is through the multiversioning of §330.

---

### 325. `StringBuilder._reserve` grows by an explicit copy, and what a `realloc` would recover is unmeasured 🟢

**Cost** 🟢 (the doublings cost ≈ 2 ms over 8 `append` calls, measured by reserving the whole buffer in advance; what a `realloc` would recover depends on the allocator and the tier, to be measured on Linux).

**The fact.** The shipped stdlib grows the buffer with an explicit copy that `array_idioms` lowers to one `memcpy`, on purpose: `branch_outline` moves the growth into a free function that the `realloc` rewrite never reaches in a stdlib build. The comment of `_reserve` says so and `string_builder_grow_ir` pins the shape. What is open is the gap with a `realloc` on Linux.

**Where.** `crates/5-stdlib/axle_stdlib/axle/text/text.axle` (`_reserve`);
`crates/5-stdlib/axle_stdlib/build.rs` (compilation of the module);
`crates/2-sema/axle_sema_passes/src/hir_passes/idioms/realloc_idiom/`;
`crates/6-tools/axle_cli/tests/integration/realloc_idiom_ir.rs`.

**Docs.** `docs/internal/sema/analyses/lowering-stamps/allocation.md` (§ `realloc_idiom`).

**Repro.** `axle build tests/bench/strings/append/append.axle -O 3 --emit=llvm`: `grep -c buffer_realloc` returns 0.

**What blocks.** A measurement on the bench VM: whether glibc extending a large block by `mremap` beats the copy.

**Guard.** `string_builder_grow_ir` stays green; a `bench` run before and after any switch to `realloc`.

**Status of the copy.** The shipped copy is a counted `for` over a fresh buffer, which `array_idioms` lowers to a single `memcpy` (pinned by `string_builder_grow_ir`) instead of an element loop guarded by a runtime overlap check. What remains open is the gap with a `realloc` on Linux, where glibc extends a large block by `mremap` without copying or touching pages; to be measured on the bench VM.

---

### 328. A class with a base always pays the pre-constructor `memset`: a `throw` allocates through `calloc` 🟢

**Cost** 🟢 (`exception_chain`: 44 ms against 33 ms for Rust, 625,000 throws over ten million calls; the share of `calloc` is not isolated).

**The fact.** Every exception has a base (`RuntimeException`), so `ctor_inits_all` stays `false`: the analysis documents "class hierarchies (`base` set) stay `false` … a base class would require the base ctor to be total too, which this pass does not track". `zero_init` derives `requires_zero_init = true` from it (`ConstructorLeavesAFieldUnwritten`), and the allocation becomes `malloc` + `memset 0`, which LLVM merges into `calloc(1, 16)`, whereas `Odd(m)` only does `super(m)` and the base constructor writes every field. The same cost applies to any derived class allocated on the heap, not only to exceptions. And the exception object is allocated on the heap even when the `catch` is in the direct caller, without anything else seeing it.

**Where.** `crates/2-sema/axle_sema_passes/src/hir_analyses/memory/ctor_init.rs` (l. 68, the `has_base` refusal); `…/memory/zero_init.rs`; `crates/3-codegen/axle_codegen_lowering/src/read/class/policy.rs`
(`needs_zero_init`); `…/alloc/heap.rs` (`construct_into`); release:
`crates/4-runtime/axle_runtime/src/exception/free.rs`.

**Docs.** `docs/internal/sema/analyses/lowering-stamps/allocation.md` (§ `zero_init`),
`docs/internal/codegen/lowering/exceptions.md` (« Catch-binding ownership »).

**Repro.** `axle build tests/bench/algorithms/exception_chain/exception_chain.axle -O 3
--emit=llvm`: `calloc(i64 1, i64 16)` in `leaf`, followed by the stores of the two fields.

**Missing fact.** (1) A class with a base is total when its own fields are all written and its `super(…)` call reaches a base constructor that is itself total (the chain is proven from the base down to the class); (2) a verdict "the object does not escape the `catch` of the direct caller", hence a stack allocation.

**What blocks.** (1) A false `true` is the worst case in this file: an owned field left unwritten gets destroyed like a live pointer (double-free). The proof must cover `may_throw` of the whole chain and the order of writes before the first `throw`. (2) The object goes through `__axle_throw` and the class table; a sema verdict that the runtime does not have is needed.

**Guard.** `exception_chain` at `-O3`: no more `calloc` in `leaf`; a `compile_pass` whose derived class forgets an owned field in the base keeps its `memset` (non-vacuity counter-check).

**Depends on.** No open entry.

---

### 330. Auto-vectorised loops have no multiversion: the base target leaves 2× to 5× to a modern CPU 🟡

**Cost** 🟡 (shipped builds; the CI bench passes `--target-cpu native` and does not see it).

**The fact.** The default target is `x86-64-v2`; only the explicit SIMD kernels (FMA,
reductions) are chosen at run time. A loop the LLVM vectoriser transforms stays at the
widest the base offers, `<2 x i64>`. With `--target-cpu native` on the measuring host:
`euler1_multiples_sum` 81.3 → 15.9 ms, `licm_hoist` 23.3 → 6.3 ms, `simd_sort` 9.3 → 8.6 ms.

**Where.** `crates/4-runtime/axle_runtime/src/simd_dispatch/`,
`axle_codegen_llvm_kernel::machine::baseline_cpu`, `.github/workflows/bench.yml` (which
already passes `--target-cpu native`).

**Docs.** `docs/internal/simd/cpu-dispatch.md`, `docs/public/vectorisation/simd-cpu-dispatch.md`.

**Measurement (gate D0 of a multiversion project, not passed).** `-O3`, 5 runs, default target
against `x86-64-v3`: `euler1` 82.2 → 42.9 ms (1.91×), `licm_hoist` 23.5 → 12.5 ms (1.88×),
`simd_sort` 1.13×, `mandelbrot` 1.06×, `bits_intensive` 1.04×, the other benches between 1.00× and
1.03× (`gather_sweep`, `euler23`, `word_freq_topk`, `nucleotides`, `math_intensive`, `sort_int`,
`euler31`, `arraylist_intensive`). The gain rises with the width: `euler1` is 82.2 (v2), 42.9 (v3),
30.1 (v4), 16.9 ms (`native`, 22 `zmm` lines in the asm against 0 at v3). Level v3 alone captures
half of the `native` gain on two numeric benches; the others see nothing. At `-O1`, the default
level, there is no vectoriser to steer.

**Missing fact.** A function multiversion for the hot loops sema stamps: one clone per level
(v3, then v4) chosen at entry from a CPU level read once. It needs a body lowered twice
(`emit_body` is re-entrant per body), one resolver per function, and a determinism rule: the
clone is lowered **without** the `contract` flag of `FpMode::Contract`, otherwise LLVM fuses
`a*b+c` on the clone alone and the result depends on the CPU.

**What blocks.** The cost against the gain: two benches out of thirteen exceed 1.3× at level v3
(the threshold set to start the project was three), and half of the gain needs level v4, with
its reservations (reduced frequency on some CPUs). Binary size (each cloned loop) and the choice
of loops add to it. To reopen when a real case measures more than `euler1` / `licm_hoist`, or
when the default base level rises.

**Guard.** `euler1`: the ratio between the default build and the `native` build stays under a
threshold on an AVX2 host; bit parity between the clone and the base (the same output forced on
each level) for every multiversioned function.

**Depends on.** §324 (an inline `fma` in the clone), §323 (the default level).

---

## Allocation and ownership

### 119. A `Shared<T>` that crosses no thread still pays the shared path 🟡

**Cost** 🟡 (an allocation per iteration in a local loop).

**The fact.** `share new Cell(i)` whose `Shared<Cell>` does not leave the iteration and crosses no thread is lowered onto the shared allocator (`axle_shared_alloc`, two-word counter, inc/dec pair, release at zero). `hir_analyses::memory::thread_locality` already proves per class that no instance crosses a thread and derives non-atomic counters from it (`RefcountAtomicity::Plain`); this fact does not reach the choice of allocator.

**What LLVM does with it, and why it is not enough.** At `-O3` the sized class cache is folded into the loop, but the allocation remains: the shared allocator is an opaque `declare`, chosen so that it can be called from several threads. The remaining cost is the allocation elision (the owned path of a `new T()` pays none of it) plus two atomic stores per instance.

**Where.** `crates/2-sema/axle_sema_passes/src/hir_analyses/memory/thread_locality/stamp.rs`
(`atomicity_for`); `crates/0-base/axle_hir_core/src/verdict/memory/refcount/refcount_atomicity.rs`
(`RefcountAtomicity`); the lowerer of `share new` on the codegen side.

**Docs.** `docs/internal/sema/analyses/lowering-stamps/layout-and-dispatch.md`
(section `thread_locality`), `docs/internal/memory/tiers/shared-refcount.md`.

**Repro.** `tests/samples/compile_pass/optimize/shared_rc_thread_local_no_spawn.axle`
(read by `crates/6-tools/axle_cli/tests/integration/thread_local_shared_rc.rs`): the loop of the final IR still carries the allocation and the release.

**Missing fact.** A cross-thread escape fact: does this `Shared<T>` reach a `spawn`, an `await`, a field read by another thread, or does it leave the function? `escape_promote` answers a neighbouring question and is the right place for the verdict.

**What blocks.** Nothing external. The fix is not to change the allocator but to **change the tier** of a local `Shared<T>`: a stamped fact that the lowerer reads (CONV-001).

**Guard.** The `compile_pass` above, doubled by an IR test: no `axle_shared_alloc` in a module where no `Shared<T>` crosses a thread. `--alloc-stats` does not see this path (it instruments the user module): only the IR half turns red.

**Depends on.** §271, §6.11, §217.

---

### 185. A task that allocates nothing in the arena still mints its `ArenaSlot` 🟡

**Cost** 🟡 (one allocation per task, in a program without an arena).

**The fact.** `slot_of` allocates a `Box<ArenaSlot>` at the first entry of each task, whether or not the program uses the arena. Both sites (`carrier/step.rs`, `task/side.rs`) pass its result to `switch_arena`. What is needed is a "mint on first use" variant: `current_or_mint` already mints unconditionally at the first switch, through a thread-local of the carrier and not of the task.

**Where.** `crates/4-runtime/axle_runtime/src/mem/arena/slot.rs` (`slot_of`,
`current_or_mint`); `crates/4-runtime/axle_runtime/src/mem/arena/mod.rs`
(re-exports); `concurrency/carrier/step.rs`, `concurrency/task/side.rs`.

**Docs.** `docs/internal/memory/tiers/arena.md` (section "Where each slot lives").

**Repro.** N `spawn` in a program in which no `HirFunction::uses_arena` is true; count the allocations.

**What blocks.** `CURRENT` must follow the context of a task whose slot is null; otherwise `current_or_mint` returns the carrier's frame slot to a loop nested in the task (corruption). A variant keyed on the address of the task's field is needed, across these three files.

**Guard.** The switch tests of `carrier/tests.rs` and a counting test on `slot_of`.

---

### 6.1 Arena tier: widen the promotion of the owned graph 🔴

**Cost** 🔴 (allocation of owned containers in a loop).

**The fact.** The dominant case (an inlined container that owns leaf children) is promoted by constructor inlining, on the stack (`owned_stack`) as in the arena (`owned_arena`), on the shared gate `escape/owned_graph.rs`. Three cases remain, each to be measured in isolation before keeping it:
- **Transitivity.** An owning container child is excluded by the `ctor_inline` gate (it refuses a child with a destructor, since promoted into the arena it would leak its children). Inline recursively.
- **Conditional branches.** Each `if` / `match` branch escapes the frame (`escape/arena`).
- **Container elements** whose type is a class without a destructor.

**Out of scope, and why.** A value that escapes the frame can never be arena (the rewind would free it): `toString()`, concat, any return. The native collections are opaque `i64` handles on escape (§3.1). Where the stack is enough, the stack wins.

**Where.** `crates/2-sema/axle_sema_passes/src/hir_passes/memory/escape/arena/` (the gate of the owned container, `ctor_inline`, is described in
`docs/internal/sema/transforms/escape-promote.md`).

**Docs.** `docs/internal/memory/tiers/arena.md` (section "The owned object graph"),
`docs/internal/memory/tiers/overview.md`.

**Missing fact.** For transitivity: the fact "the child is itself owned and has no destructor". For branches: an escape per path.

**What blocks.** The proof that a graph is closed (too costly without a dedicated analysis); the per-branch escape has no consumer today.

**Guard.** An IR test per case (nested owned container released by the rewind).

**Depends on.** §6.1b.

---

### 6.1b Arena tier: residual debt 🟢

**Cost** 🟢 (dead code and an armed trap, no hot path).

- **`axle_arena_reset` (free-all) is dead ABI code.** The constant
  `ARENA_RESET_TO_MARK` and the re-export `axle_arena_reset` exist
  (`crates/0-base/axle_common/src/abi/symbol.rs`,
  `crates/4-runtime/axle_runtime/src/ffi/ffi.rs`); only the tests and a fuzz
  target call it (`ARENA_RESET` documents that codegen emits no call to it). Removing it reorders
  `InternalRole`, which is the bincode format of `stdlib_meta.bin`: bump of
  `CURRENT_SCHEMA_VERSION` and regeneration of the blob. Outside the safety commit.
- **Two cursors on the same bytes.** `ArenaChunk::legacy_cursor` serves
  `axle_arena_allocate`; the inline bump advances `@axle_arena_cursor`;
  `axle_arena_alloc_slow` resets `legacy_cursor` to zero when it hands a chunk to the inline path. Mixing the two on one chunk aliases two allocations.
  Unreachable today (no codegen site calls `axle_arena_allocate`);
  to be handled with §3.2, which wants to expose `axle_arena_allocate` to `.axle`.

**Where.** `crates/4-runtime/axle_runtime/src/mem/arena/mod.rs` (tests
`legacy_allocate_and_reset_basic`).

**Docs.** `docs/internal/memory/tiers/arena.md` (legacy path, `ARENA_RESET`).

**Guard.** A test that fails if two paths touch the same chunk, or the removal of `axle_arena_reset` with regeneration of the blob.

---

### 271. Atomic reference counts in code that never leaves the thread 🟡

**Cost** 🟡 (verification paths, not the hot rendering).

**The fact.** `atomicrmw` and `fence` instructions remain in the verification paths of a program that launches a task pool. `thread_locality` keeps the atomic counters because its confinement proof is per class, not per path.

**Where.** `crates/2-sema/axle_sema_passes/src/hir_analyses/memory/thread_locality/`.

**Docs.** `docs/internal/memory/tiers/shared-refcount.md`.

**Missing fact.** A per-path confinement, or a class none of whose instances crosses a `spawn` while the program launches one.

**What blocks.** The per-class proof; moving to a per-path proof is a separate analysis workstream.

**Guard.** A sample in which a `Shared` class never crosses a `spawn`, and an IR test for the absence of `atomicrmw` in the function concerned.

**Depends on.** §119.

---

### 217. Five refcount guard branches per iteration, and why LLVM keeps them 🟡

**Cost** 🟡 (the loop body of the shared allocation).

**The fact.** The loop body of `shared_rc_micro` carries two overflow checks (one per merged inc) and three underflow `switch` instructions, each with an arm to `axle_panic_msg`. None can be eliminated: `axle_shared_alloc` is an opaque call, so LLVM does not know that the returned block has `strong == 1`.

This is not a defect: the guards are correct, weighted cold, and cheap next to the allocation. It is recorded because it is why the counts stay unprovable, and because it bounds what the removed pair can gain.

**Where.** `crates/4-runtime/axle_runtime/src/mem/shared/shared_obj.rs`;
`crates/3-codegen/axle_codegen_lowering/src/` (lowering of the inc/dec).

**Docs.** `docs/internal/runtime/modules/memory.md` (section `Shared<T>`),
`docs/internal/runtime/modules/native-ir-leaves.md`.

**Missing fact.** A `!range` metadata on the value returned by the allocation, or a gate that tells LLVM the initial count.

**What blocks.** `axle_shared_alloc` is deliberately outside the native-IR fold (its `thread_local!` does not cross the boundary, see §6.11).

**Guard.** Count the guard branches per iteration in the IR of `run` (`shared_alloc_fold_keeps_noalias_ir.rs` holds the attributes of the cache calls).

**Depends on.** §6.11, §119.

---

### 272. A pointer base that comes from an `i64` loses its provenance, and its accesses are `align 1` 🟡

**Cost** 🟡 (raw buffer accesses in numeric loops).

**The fact.** A pointer rebuilt by `inttoptr` from an integer is opaque to alias analysis. `ptr_offset` reduces `(p as i64 + k) as ptr<T>` to a `getelementptr inbounds`, visible to SCEV, but the **base** always comes from an `i64` (the `Mem.addressOf` API), so two buffers remain indistinguishable. Raw accesses are emitted without an alias tag and at `align 1`: this is the deliberate fix of a punning miscompile (`metadata.md`, "Guards for raw-pointer accesses").

**Where.** `crates/3-codegen/axle_codegen_lowering/src/mem/` (`mem/`: the emission path); the fusion `(p as i64 + k) as ptr<T>` is `crates/2-sema/axle_sema_passes/src/hir_passes/memory/ptr_offset.rs`, its IR guard `crates/3-codegen/axle_codegen/tests/ptr_offset_ir.rs`.

**Docs.** `docs/internal/codegen/optimization/metadata.md` (section "Guards for raw-pointer accesses").

**Missing fact.** A base provenance (the original buffer) carried to the pointer, which `i64` does not transport.

**What blocks.** The `Raw` model itself (stdlib surface); the `align 1` fix must not be undone without a proof of non-overlap.

**What is established.** A provenance deduced by sema only covers the case where the allocation and the access are in the same function, without an intermediate `i64` stored or passed; the voxel loops receive their base through an `i64` field or parameter (see §308), out of reach of such a proof. The workstream is therefore a change of model (a typed pointer that carries its original buffer through fields and calls, with `!alias.scope` emission through the gates of `axle_codegen_llvm_kernel`), not a pass.

**Guard.** A sample of two `Raw` buffers where one loop reads one and writes the other, and an IR test for the absence of `alias` or reload between the two.

**Depends on.** §6.3.

---

### 6.11 Cross-language LTO: inline the allocation cache into user code 🟡

The `Shared` allocation cache remains an out-of-line call in user code, and the microbench gain is a ceiling, not an average gain.

**The fact.** `axle_runtime/build.rs` carries `NATIVE_IR_LEAVES`: each entry is a Rust file compiled alone to IR, which `axle_codegen` folds into the user module as `available_externally`. It is per function, with no LLVM version coupling. The gate is `-O ≥ 2` (`runs_optimiser`), host target and allocation counting off (`compiler/fold.rs::import_native_ir`): at `-O1`, `-O0`, cross-compiled, or under `--alloc-stats`, the leaves remain out-of-line calls.

The boundary: the thread-local block cache cannot be a leaf. A crate's `thread_local!` carries a symbol mangled with the crate hash, so a leaf compiled in isolation would name a different one from the one in the linked staticlib. Hence two `#[no_mangle]` symbols `axle_shared_cache_{alloc,free}` and an out-of-line call.

The gain: a manual prototype on the `Shared` microbench, saturated in allocation, shows a net gain with LTO, with identical output. On a real program (voxel), `axle_shared_cache_*` does not appear among the undefined symbols: it allocates no `Shared` on its hot paths. The microbench gain is therefore a ceiling.

The pattern: the most frequent remaining calls are cold traps (`axle_panic_oob`, `axle_panic_msg`, size cost §6.8), then `axle_string_pool_free`, `axle_has_exception`, `__axle_runtime_huge_free`. The first two go through `CACHE.with(…)` and `CURRENT_EXCEPTION.with(…)`: what remains hot behind the boundary is hot because it is a per-thread cache or slot, and the `thread_local` is precisely what forbids making it a leaf. `__axle_runtime_huge_free` touches no TLS and could be a leaf, but its body is trivial under Windows
and the instrumented profile puts its hooks on Axle functions: a blind swap, not to be done without a measurement that quantifies it.

What is in place: `import_ir_as_available_externally`
(`crates/3-codegen/axle_codegen_llvm_kernel/src/module/fold/link.rs`) folds a whole bitcode blob into `available_externally`, globals included. This choice is deliberate: internalizing would give the user module its own copy of the runtime state (and of the cache thread-local), and two caches on one thread silently migrate blocks. The bitcode is delimited by its length, aligned to four bytes: do not add a terminator.

**Where.** `crates/4-runtime/axle_runtime/build/native_ir.rs` (`NATIVE_IR_LEAVES`);
`crates/4-runtime/axle_runtime/src/mem/recycle/shared_cache.rs` (header);
`crates/3-codegen/axle_codegen_llvm_kernel/src/module/fold/link.rs`.

**Docs.** `docs/internal/runtime/modules/native-ir-leaves.md`.

**What blocks.** Still to build: the source of the bitcode (shipped next to the archives, in the same compilation), its loading from `AXLE_LIB_DIR`, and the call in `prepare_user_module`. Open questions: the compile cost of merging the stdlib IR into each module at `-O ≥ 2`, and the effect on a real program. Tooling blocking the second measurement: `--emit bitcode` does not carry the merged Axle stdlib: a program calling `std::sys::process::argc` fails to link on `__axle_stdlib_process_argc`.

**Guard.** `shared_alloc_fold_keeps_noalias_ir.rs` (attributes of the cache calls);
the bench `tests/bench/memory/shared_rc_micro` with identical output. A fifth artifact shipped without the `.bc` compiles, links and runs without LTO, without error: `check_staticlib_set_is_complete.sh` holds four stems, not five.

**Cost** 🟡 (alloc-bound only; a ceiling, not an average gain).

**Depends on.** §119, §217, §6.8, §6.9.

---

### 6.10 The density of a class hierarchy is left on the table 🟢

**Cost** 🟢 (object padding, no time).

**The fact.** `field_layout` no longer permutes either end of an inheritance edge: a base method addresses its fields through the layout of the base and runs on a derived instance, so two independent permutations placed an inherited field at two offsets (a silent miscompile, fixed). The price is padding: every class in a hierarchy is laid out as declared.

**Lead.** Permute the derived class's own fields while pinning the inherited prefix to the base's layout. This requires `slots_for` to take an imposed prefix and the base to be processed before its derived classes (topological sort on `base`).

**Where.** `crates/2-sema/axle_sema_passes/src/hir_analyses/layout/field_layout/mod.rs` (fills `HirProgram::field_slots`) and `…/field_layout/slots.rs` (`slots_for`); `crates/3-codegen/axle_codegen_lowering/src/read/class/layout.rs` (the only reader of the table, guarded by `error/msg/invariants/types.rs`).

**Guard.** `tests/samples/compile_pass/oop/inherited_field_write_survives_the_return.axle`:
the permutation must not reintroduce the double offset; the unit test `test_run_leaves_both_ends_of_an_inheritance_edge_as_declared` holds the same invariant on the sema side.

---

### 6.5 Emission shape: aggregates, epilogue, type-id, enum payload, lifetime markers 🟡

**Cost** 🟡 (size and shape of the code; the run-time gain is marginal).

Each point changes the shape of the emitted IR, without any change in surface behaviour.

- **Aggregates by `insertvalue`.** Initializations of fixed-size tuples, structs and arrays emit `alloca + memset + N stores`. When escape proves that no address leaks, lower them as a chain of `insertvalue` (or as a constant when everything is literal) so that LLVM keeps the aggregate in registers.
  **Where.** `crates/3-codegen/axle_codegen_lowering/src/aggregates/` (`mod.rs`: the tuple and array literals, alloca at entry then stores).
  **Missing fact.** The non-escape proof (sema, `escape`).
- **Unified epilogue.** A single `epilogue` block instead of a `ret` per exit path, reusing `ctx/cleanup/steps`. The `spawn` thunk (`concurrency/launch/thunk.rs`) bypasses the chain deliberately: any implementation must preserve that escape hatch. Unwinding follows the same proof and must not be attempted separately (the duplicated unwind edges are carried by `BranchProfile::ExceptionUnwind`). The gain is size, not time. The three constraints are in `docs/internal/codegen/lowering/exceptions.md`.
- **Type-id omitted for classes never downcast.** Add `has_dynamic_dispatch: bool` to `HirTypeDef::Class`, stamped by a sema scan; codegen elides the type-id store at allocation when it is false. The scan must also clear any class that the exception machinery type-checks (`catch (e : T)` reads the stored type-id): this is done with the owner of exception dispatch, not in isolation. **Where.** `crates/3-codegen/axle_codegen_lowering/src/alloc/heap.rs`
  (`stamp_type_id`, `construct_into`); `…/types/rtti_tag.rs`. **Docs.**
  `docs/internal/codegen/types/type-mapping.md` (section `__type_id`).
- **Reading the enum payload by spill + GEP instead of `extractvalue`.**
  `bind_enum_payload` (`crates/3-codegen/axle_codegen_lowering/src/expr/match_enum.rs`)
  spills the whole enum into an alloca, then `struct_gep` + load for each bound field, whereas the value is already an SSA aggregate and each index is constant.
  `extractvalue` reads without memory. No new sema fact, but the reinterpretation of the storage is an alignment invariant (`max_align`) to keep.
  **Docs.** `docs/internal/codegen/lowering/control-flow.md` (the `match` and `expr/match_enum.rs`).
- **`llvm.lifetime` markers on the allocas that `mem2reg` promotes.** At `-O0` none is emitted; at `-O1` and beyond, a `start`/`end` pair is placed on each entry alloca, including promoted scalars, where it is dead.
  `entry_slot` does not have the slot's class at hand: skipping these slots requires the caller to pass the stamped class. Marginal (to be confirmed).
- **A field read on a struct passed by value copies the struct on each read.**
  `field_read_base_ptr` (`crates/3-codegen/axle_codegen_lowering/src/mem/field.rs`)
  goes through `as_ptr_or_spill` (`crates/3-codegen/axle_codegen_lowering/src/state/spill.rs`),
  which materializes in an entry alloca any value that is not already a pointer: a parameter of type `struct`, already housed in its entry slot, is therefore re-read as a value then copied into `recv.tmp`, once per field read. Counted in the raw IR at `-O3`: 76 temporaries in `md5sum` (380 references), 172 in `jpeg` (860), for structs of 16 to 120 bytes. The parameter's slot already exists: `getelementptr` into it.
  **Missing fact.** No sema fact: it is the read that must prefer the slot to the temporary.
- **A value-typed `let` goes through an alloca and is re-read at each use.** The fdct of `tests/programs/jpeg` (`transformRowLineVector`) places 32 allocas of `<16 x i32>` per call, stores its arguments there, then reloads `pair` twice (`evenBytes` / `oddBytes`). Same family: `addrs : i64[16]` in `md5BatchInto` keeps its alloca at `-O3`, with 16 stores + 16 loads per group of sixteen messages, because the fill loop with a conditional index prevents SROA; unrolling its sixteen iterations, which have a literal bound, is enough. An SSA value, when the initializer is pure and the address is never taken, removes the round trip.
- **Positive divisor with a possibly negative dividend** (E-4, divisor half).
  `positive_range` only reads values in `nonneg_values`, which the engine only fills if the dividend is also proven non-negative (`mark_nonneg` couples the two operands). Marking the divisor independently in `range/eval.rs` is the sound extension.
  **Docs.** `docs/internal/sema/analyses/value-range/div-guard.md`.

---

### 6.4 Long-tail IR optimizations: LSR, stack array, DSE, CSE, LICM, reduction 🔴

Several long-tail optimization forms are not established by sema: the compute loops remain scalar and their temporaries remain in memory.

**The fact.** Nine workstreams, each with its own status:

- **Loop strength reduction in sema.** Detect `(loop_var * const) + invariant`.
  Expected gain on matrix computation and stride loops at `-O0`. About one day
  of sema work.
- **Widen stack array promotion.** An `ArrayRepeat` with a literal count is already
  materialized as a stack aggregate, under `STACK_ARRAY_MAX_COUNT` (64) and
  `STACK_ARRAY_BYTES_THRESHOLD` (512), and only for a fill without side effect of a
  slot that is not `headered`. Two independent thresholds.
- **Mem2reg on the sema side.** SSA construction by phi at the header of each loop.
  It is the main bottleneck at `-O0`. Multi-day.
- **Non-trivial inlining.** Extend `inline_trivial` to bodies of 2 to 3 instructions.
  Multi-day.
- **Dead store elimination (DSE).** Remove stores that are rewritten without an
  intermediate read, preserving a side-effecting RHS. Low gain. DCE does not remove
  a dead store, and no DSE pass exists.
- **CSE beyond the block.** Intra-block CSE of pure arithmetic is delivered
  (`hir_passes/redundancy/cse`).
- **LICM beyond first-level invariants.** Delivered: `let x = <invariant>` at the
  top level, invariant subexpression extracted by a preamble temporary
  (`LocalMinter`), call to a function proven pure (`memory(none)`) and non-throwing
  (`hir_passes/loops/licm`).
- **Reduction recognition beyond `+`.** `auto_vectorize` recognizes the additive
  accumulator (`reduce.rs`). Any other operator (`max`, `min`, product,
  subtraction) leaves the loop scalar. Each operator needs its identity seed and its
  horizontal reduction. Gain: vectorization unblocked on these loops.
- **Elimination of refcount inc/dec pairs.** When a local is proven to be the sole
  owner (no alias read), the pair can be dropped. Low gain.

**Where.** `crates/2-sema/axle_sema_lowering/src/hir_builder/expr/mem/array_repeat.rs` (stack
array); `crates/0-base/axle_common/src/limits.rs` (ceilings);
`crates/2-sema/axle_sema_passes/src/hir_passes/redundancy/dce.rs`;
`crates/2-sema/axle_sema_passes/src/hir_passes/redundancy/cse`;
`crates/2-sema/axle_sema_passes/src/hir_passes/loops/licm`;
`crates/2-sema/axle_sema_passes/src/hir_passes/loops/auto_vectorize/reduce.rs`
(`ArithOp::Add` only).

**Docs.** `docs/internal/memory/tiers/stack.md` (two independent thresholds);
`docs/internal/sema/transforms/structural.md` (no DSE pass);
`docs/internal/sema/transforms/cse.md`; `docs/internal/sema/transforms/licm.md`.

**What blocks.** For the stack array: raising the ceilings towards
`STACK_ALLOC_BYTES_MAX` requires an escape proof that the lowering site does not have,
because it decides before `hir_passes::escape`. For CSE: remain the memory read behind
an invalidation table, and the inter-block CSE (GVN), which requires liveness at the
boundaries. For LICM: remain the loop condition and the `for-of` iterable header (nothing is hoisted out of them), and invariance across pointer stores, blocked by
the coarse veto `body_writes_memory` (no alias analysis).

**Cost** 🔴 (compute loops; some entries are multi-day).

**Depends on.** §119, §271.

---

### 5.8 Follow-ups of the scalar optimizers: TRE, LICM, CSE, peephole 🟡

The post-verification scalar optimizers (TRE, LICM, CSE, peephole) accept only their base case: each is safe by omission.

**The fact.** The post-verification optimizers (`self_tail_call`, `licm`, `cse`, peephole) are delivered cautiously; each leaves a documented "unbranched" edge. These are throughput gains, not correctness gaps: each is safe by omission.

- **TRE**: handles only direct self-recursion with scalar parameters passed by value. Remain: mutual tail recursion (requires an SCC of the call graph) and non-terminal recursive calls. A non-scalar `own` parameter is refused by design (`ParameterOwnsItsArgument`): overwriting its shadow would leak.
- **LICM**: see §6.4; remain the non-scalar invariants (reasoning about drop order) and invariance across pointer stores (aliasing).
- **CSE**: intra-block, pure non-trapping arithmetic. Remain CSE across a control-flow join (inter-block liveness) and div/mod candidates (which require a trap-position analysis).
- **Peephole**: the reductions `x % 1` and `c ? x : x` are guarded by the purity of literal/local leaves. Remains: extend the purity oracle to proven-pure subtrees (a call to a function stamped `nofree`/`readnone`).

**Where.** `crates/2-sema/axle_sema_passes/src/hir_passes/loops/self_tail_call/`,
`hir_passes/loops/licm/`, `hir_passes/redundancy/cse/`, `hir_passes/numeric/peephole.rs`.

**Docs.** `docs/internal/sema/transforms/tail-call-tre.md`,
`docs/internal/sema/transforms/licm.md`, `docs/internal/sema/transforms/cse.md`.

**Cost** 🟡.

---

### 15.9 Catalogue of performance opportunities (sprint-02 audit) 🟡

Some thirty opportunities and missing LLVM attributes have no follow-up pass: their long tail awaits the resumption of the `-O0` level.

**The fact.** Source: the performance audit of sprint 02 (git history): some thirty opportunities and missing LLVM attributes, ranked by gain and cost. The head entries are already here. The long tail (escape to TBAA, unrolling heuristics, partial inlining, profile-guided branching) deserves a follow-up pass when the work on the `-O0` level resumes.

**Docs.** `docs/internal/codegen/optimization/` (folder present, `overview.md` and
`attrs-fn.md` among others).

**Guard.** No guard of its own: the entry is an index.

**Cost** 🟡.

**Depends on.** §6.3, §6.4.

---

## Compile time on the sema side

### 186. The trait dispatch rows are re-derived by every caller of `TraitRows::of` 🟢

`TraitRows::of` rebuilds the table keyed by trait (`build_by_trait`) at each call, and a dozen sema sites call it.

**The fact.** `crates/2-sema/axle_sema_facts/src/call/resolution/trait_rows.rs` holds `build_table` and `build_by_trait`; `TraitRows::of(program)` runs `build_by_trait` and appends the box rows each time. Its module doc requires that two derivations over one program agree, which is what makes recomputing safe, and also what a shared value would have to preserve. The call sites counted by search number about fourteen outside tests; the earlier count of three (`async_check`, `may_throw`, `trait_dispatch_rows`) no longer matches the code.

**Where.** `crates/2-sema/axle_sema_facts/src/call/resolution/trait_rows.rs` (`TraitRows::of`, `build_by_trait`); the callers are found with `TraitRows::of(`.

**Docs.** `docs/internal/sema/analyses/effects.md` (derivation of the `throws`),
`docs/internal/sema/analyses/lowering-stamps/layout-and-dispatch.md` (dispatch table).

**What blocks.** The program changes between the calls (transformations,
`trait_box_synth`, instantiation); a shared value is safe only if every pass in the
interval leaves the class, trait and method tables unchanged, which is a scheduling
decision.

**Guard.** An `opt_floor_equivalence` run and a test asserting
`build_by_trait(before) == build_by_trait(after)` over the interval.

**Cost** 🟢 (compile time, once per build).

---

### 528. Class invariants are checked by re-resolving each method at every turn 🟡

**The fact.** Since `reach` removes the bodies that `main` does not reach, `relational`
only works on the program. Its largest phase remains: the derivation of the class
invariants, over the classes actually constructed.

Measurement on a large program (381 classes visited, 215 verified):

| Step | Time | Calls |
|---|---|---|
| `verify` | ~200 ms | 435 rounds |
| of which `solve_body` | ~180 ms | 1219 resolutions |
| `infer` | ~25 ms | 381 |

`verify` is a larger fixpoint: at each round, `solve_body` re-runs the data flow of each method that reassigns a field, whereas only the assumed set has changed from one round to the next.

Cloning the body and rebuilding the CFG weigh almost nothing (under 15 ms in total). The cost is the data flow itself, and within it the closure of the field keys at each node.

**Repro.** `axle build --verbose` in a project that depends on a library crate: read the `relational` line. An `Instant` around `infer` and `verify` in `class_invariants` gives the breakdown.

**Where.** `crates/2-sema/axle_sema_passes/src/hir_analyses/bounds/relational/invariant/invariant.rs`
(`class_invariants`, `verify`), `.../invariant/invariant_solve.rs` (`solve_body`).

**Docs.** `docs/internal/sema/analyses/` (relational bounds),
`docs/internal/sema/transforms/reach.md`.

**Leads.**
1. Re-run at a round only the methods whose assumed set has lost an edge that they name: the others return the same verdict.
2. Do not derive for a class none of whose candidate terms is an array length: an invariant between two scalar fields only discharges an access by transitivity with a length. To be proven before it is applied, otherwise it is a lost elision.

**Tried and removed.** Querying the methods one by one, applying each removal at once and without asking again a method that has already answered under the final set: `relational` gains about 9 %, but the binary of a three-crate program changes. The verification therefore depends on the order of the questions: it is not monotone in the assumed set. Any lead that changes this order must first explain why.

**Guard.** `opt_floor_equivalence`, the integration corpus and the IR floors unchanged; the tests of `relational_class_invariant_stamp.rs`.

**Cost** 🟡 (on the order of 15 % of a compilation).

---

### 530. Ownership facts are rebuilt by each pass that reads them 🟡

**The fact.** `OwnershipFacts::build` is a snapshot of the whole program. Almost all of its cost is `store_away::build`, which walks each body to find out which parameter is guarded. A compilation builds fifteen of them, one per pass that needs it.

Measurement on a large program (9,449 functions):

| Derivation | Calls | Cumulative time |
|---|---|---|
| `store_away::build` | 15 | ~230 ms |
| `returns_fresh::compute` | 3 | ~70 ms |
| call graph (`from_hir::build`) | 8 | ~60 ms |
| `suspending::derive` | 1 | ~20 ms |
| `EnumeratedCalls::build` | 4 | not measured |

| Pass | Where |
|---|---|
| ownership check | `hir_checks/ownership/mod.rs` |
| `async_check` | `hir_checks/concurrency/async_check.rs` |
| escape (twice) | `hir_passes/memory/escape/mod.rs` |
| owned strings | `hir_analyses/memory/ffi_string_ownership/facts.rs`, `returns_owned_string.rs` |
| thread locality | `hir_analyses/memory/thread_locality/run.rs`, `thread_result_release.rs` |
| object sharing, payload binders, string acquisition | `hir_analyses/memory/object_sharing/mod.rs`, `payload_binder_move.rs`, `string_acquire/driver.rs` |
| `synth_destructors`, `drop_insertion` | once each |

Within a pass, the snapshot is shared: `drop_insertion` and `synth_destructors` now build only one. What remains is the sharing **between** passes.

In `drop_insertion`, the rest of the time is elsewhere: the per-function preparation (`Walker::for_function`, about twenty walks of the body), `returns_fresh::compute`, the disqualification walk of `FieldPlan::build`, and the stamping of unwind cleanups.

**Repro.** `axle build --verbose` on a large program, then an `Instant` around each `OwnershipFacts::build`.

**Where.** `crates/2-sema/axle_sema_facts/src/ownership/retention.rs`
(`OwnershipFacts::build`), `crates/2-sema/axle_sema_facts/src/ownership/param/store_away.rs`.

**Docs.** `docs/internal/sema/transforms/drop-insertion.md`.

**What blocks.** A cache between passes is correct only if each pass that changes what the snapshot reads invalidates it, and it reads three things: the bodies (`store_away`), the signatures, and the parameter stamps (`body_keep`, `container_move`).

The simple case gains almost nothing: two consecutive check passes, which take the program only for reading, could share safely, but almost all the readers are passes that rewrite or stamp.

What is needed is dependency-based invalidation: each pass declares what it changes (bodies, signatures, parameter stamps), and the snapshot is rebuilt only if one of its three sources has moved. A stale snapshot costs a leak or a double release.

**A lead that does not require a cache.** `returns_fresh::compute` asks every candidate body again at each round. Only the callers of a function whose verdict has risen need re-evaluation.

**Guard.** The compile-and-run corpus and `opt_floor_equivalence` unchanged; a test that, after each pass, compares the cached snapshot to a rebuilt snapshot; the raw IR byte-for-byte identical on the benches and `compile_pass`.

**Cost** 🟡 (compile time, on the order of 20 % of sema).

---

### 646. About ten checks each walk the whole program on their own 🟢

**The fact.** In the table of blocking checks, about ten lines do almost nothing other than walk each body looking for a shape: `impl_unsupported_call`, `shared_value_type`, `unsupported_features`, `aggregate_equality`, `print_args`, `allocation_count`, `return_type`, `range_check`, `shared_trait_destroy`, `own_arg_temps`. Each costs a complete walk, and they all cost about the same: the price of the walk, not that of the rule.

**Repro.** `axle build --verbose`: the cited lines are at the same time, within 20 %.

**Missing fact.** A shared walk: a visitor that carries several read-only rules and calls all of them on each node. The kernel already orders the `Verify` lines; it lacks the ability to merge consecutive ones.

**Where.** `crates/2-sema/axle_sema_passes/src/pipeline/checks_schedule.rs`,
`crates/2-sema/axle_sema_kernel/src/pass/`.

**Guard.** The `compile_fail` samples of each rule, and the order of diagnostics unchanged (they are sorted on output).

**Cost** 🟢 (a few percent of sema).

---

### 647. Three walks written by hand next to a shared gate 🟢

**The fact.** Several passes each redo, with its own visitor, a read that another already owns. Each copy is one more walk of the program, and a rule that can diverge.

| Reading | Copies | Gate to keep |
|---|---|---|
| functions named as values | `enumerated_calls::functions_used_as_values`, `memory::address_taken`, `reach::references` | a single reading, which the three filter |
| direct calls grouped by callee | `nonneg_params::CallSites`, `interproc_fault::collect_call_sites`, `nullability::body_reading` | a call table in `axle_sema_facts::call` |
| rewritten parameters, plus borrow captures | `bounds::range::collect::collect_rewritten_params` | `HirBlock::binding_writes`, once `HirExprKind::write` can classify a borrow capture |

The last case comes from a gap: `CaptureMode::Borrow` exists, no pass produces it, and `HirExprKind::write` does not count it as a write. The day a lowering produces it, all the readers of `binding_writes` will miss it.

**Repro.** Read the three files of each row: same visitor, same condition.

**Where.** `crates/2-sema/axle_sema_passes/src/hir_analyses/shared/enumerated_calls.rs`,
`crates/2-sema/axle_sema_passes/src/hir_analyses/memory/address_taken.rs`,
`crates/2-sema/axle_sema_passes/src/hir_passes/reach/references.rs`,
`crates/2-sema/axle_sema_passes/src/hir_analyses/arithmetic/nonneg_params/call_sites.rs`,
`crates/0-base/axle_hir/src/expr/places/writes.rs`.

**Guard.** The raw IR identical on the benches and `compile_pass`; for the borrow capture, a test in `writes.rs` that classifies it.

**Cost** 🟢 (a few walks per compilation; above all a risk of divergence).

---

## Calls, inlining and attributes

### 269. Nothing says that a function runs only once 🟡

A singleton constructor or a startup function, which runs only once, is folded into huge bodies by a forced `alwaysinline`.

**The fact.** Singleton constructors and startup functions run only once. A forced `alwaysinline` at all levels folds them into huge bodies (unrolled file-polling loops). Since then, the cost is governed by LLVM's cost model, which also does not know that a singleton constructor runs once.

**Where.** `crates/2-sema/axle_sema_passes/src/hir_analyses/dispatch/inline_decision.rs` (the
only frequency channel is `f.heat == Heat::Cold`, l. 103 and 181, set by the `@heat(cold)` annotation of the source: no "called once" fact is computed).

**Docs.** `docs/internal/sema/analyses/tail-call-inline.md`.

**Missing fact.** A "called once" fact computed from `main` and the singleton constructors. A frequency hint (`cold` / `optsize` on the entry point and on what only it calls) is a fact that sema could establish (call graph from `main`, outside any loop) and that nothing establishes.

**What blocks.** A decision by the inlining pass that consumes the fact.

**Guard.** An IR-size and binary-size measurement of a reference program at `-O2`, before and after; an IR test on a constructor called once that carries the attribute.

**Cost** 🟡 (size and compilation of startup or rendering code).

**Depends on.** none.

---

## Concurrency and scheduling

### 145. The injector is a single `Mutex<VecDeque>`, taken by each frame `spawn` 🔴

Every distributed `spawn` goes through a single lock, with no ceiling measured to date.

**The fact.** `injector::publish` and `take` take a single lock (`Injector::queues`,
a `Mutex<Queues>`) on a single queue: it is the passage point of every distributed `spawn`, crossed twice per task (publication by the owner, taking by the taker). A `queued` length read without the lock avoids the lock when the queue is empty. The lock is correct, its window is short, and the targeted wake-up (`carrier::load::wake_a_taker`) prevents a carrier from spinning while idle.

**Where.** `crates/4-runtime/axle_runtime/src/concurrency/distribute/injector/mod.rs`;
`concurrency/carrier/load.rs` (`wake_a_taker`).

**Docs.** `docs/internal/runtime/modules/concurrency/injector-and-loans.md` (section "The injector"; the wake-up batch is `carrier/load.rs`).

**Missing fact.** The carrier that publishes does not know which peer will take, so it has no one to hand the block to without a shared rendezvous. A scalability measurement (`tests/bench/concurrency/fan_out_scaling`) has shown no ceiling due to the lock: the curve follows the number of workers. The entry therefore remains theoretical.

**What blocks.** The remedy: an injector per target carrier (the owner draws a peer and writes into its queue), which assumes a depth counter per carrier and a choice policy; or a queue with a spin lock per bucket.

**Guard.** `tests/bench/concurrency/fan_out_scaling` at `AXLE_CARRIERS` = 4 and 8, with a floor on the ratio; a flat curve must turn red. `spawn_burst` stays green.

**Cost** 🔴 (each distributed `spawn`), but theoretical to date.

**Depends on.** §208, §149.

---

### 146. The end of a coroutine offload job wakes all the carriers parked on its condvar 🟡

Each end of a coroutine job wakes all the carriers parked on the offload condvar.

**The fact.** `offload/pool.rs` signals the end of a coroutine job
(`Completion::Broadcast`) by `notify_all()` on a process-global `Condvar`, and `Pool::has_pending` reads a global `in_flight`: two facts shared by all the parked carriers. A `Completion::Kick` job wakes only the mailbox of the carrier that submitted it and does not enter `in_flight`.

Nothing is wrong: it is the same sharing as §139, seen through its cost. Widening the pool without touching the `notify_all` moves the cost.

**Where.** `crates/4-runtime/axle_runtime/src/concurrency/coro/offload/pool.rs`
(`Completion`, `has_pending`); `concurrency/coro/offload/mod.rs`.

**Docs.** `docs/internal/runtime/modules/concurrency/coroutines-and-blocking.md` ("One pool, two submit doors").

**What blocks.** The remedy: a queue per worker (work-stealing) and a counter per bucket, hence no mass wake-up: the same remedy as §145.

**Guard.** A test in `concurrency/coro/tests.rs` that parks several carriers on the offload wait, completes a single `Broadcast` job and counts the wake-ups: a single carrier resumes. To be measured: the concurrency bench with `OFFLOAD_POOL_SIZE` swept at the same time as `AXLE_CARRIERS`.

**Cost** 🟡 (mass wake-up at each finished job of a coroutine client).

**Depends on.** §139, §145.

---

### 148. A distributed `spawn` followed by an `await` costs clearly more than the same local round trip 🔴

A distributed `spawn` followed by an `await` costs clearly more than the same local round trip, and the overhead lies in system time.

**The fact.** A single task in flight at a time, with a body of three operations: on the carrier alone (local, with no crossing) execution is on the order of a microsecond per round trip; as soon as a peer exists, the cost shifts to system time: it is the kernel that is called, not the program computing. This is not a regression of `AXLE_CARRIERS`: the `spawn` of a frame already went to a peer.

The mechanism: two cross wake-ups per round trip: the frame publishes the block, parks on the handle; a peer is woken on the injector, takes the block, runs it, posts the result into the owner's inbox, then goes back to sleep, and the owner must in turn be woken. Four synchronization objects for three additions.

Measurement (50,000 round trips, on 24 CPUs, `-O3`): ≈ 284 ns per round trip at
`AXLE_CARRIERS=1`, ≈ 550 ns with two carriers, ≈ 1,000 ns at the default: a factor of 3.5 between the local and the distributed.

A lead already in place: an `await` on a block that no peer has taken takes that block back (`distribute/loan.rs::take_back`, l. 161) and runs it on the carrier of the awaiter: the fact "the owner is going to park" is therefore partly established at the point of the `await`. What remains is the case where a peer has already taken the block, and the cross wake-up that follows.

**Where.** `crates/4-runtime/axle_runtime/src/concurrency/distribute/injector/`;
`concurrency/distribute/loan.rs`; `concurrency/task/side.rs`; `concurrency/wait/drive.rs`.

**Docs.** `docs/internal/runtime/modules/concurrency.md`.

**Repro.** `AXLE_CARRIERS=1 ./target/debug/axle bench
tests/bench/concurrency/spawn_await_throughput/spawn_await_throughput.axle`
against the same without the variable; the gap is in the `system` column.

**Missing fact.** The missing fact is not "who owns the handle" but "will the calling frame park on it". `spawn` and `await` are two separate HIR nodes and nothing pairs them.

**What blocks.** The remedy: keep the round trip local when the calling frame is going to park on the handle, which assumes the fact above. Lead without this fact: an `await` on a handle whose block is still in the injector takes it back instead of parking (a race with `take` to be settled, but it removes the peer's wake-up).

**Guard.** `spawn_await_throughput` with a ceiling on the ratio between the default and `AXLE_CARRIERS=1`, and a `system` column that no longer dominates; the bench at `AXLE_CARRIERS=1` unchanged.

**Cost** 🔴 (the `spawn`/`await` rendezvous path of a frame).

**Depends on.** §145, §180.

---

### 149. The carrier that boots runs none of the tasks it launches 🟡

The carrier that boots runs none of the tasks it launches, and the "N−1 workers" tier is no longer established.

**The fact.** `injector::takeable` refuses the owner its own task, which makes true the migration "at most once, and only before having run". Carrier 0 owns everything `main` launches, so it takes none of it and waits. A pool of N carriers is a pool of N−1 workers.

To be re-measured: the owner now takes back a task that no peer has taken after `RECLAIM_AFTER` (`injector/route.rs::reclaim`, `carrier/load.rs::a_peer_may_take`). A task that has not run binds no thread, so the take-back does not touch the guarantee that holds `TASKS` without a lock; the forbidden act is the theft of a **parked** task. The tier "two carriers = one worker" is therefore no longer established.

**Where.** `crates/4-runtime/axle_runtime/src/concurrency/distribute/injector/route.rs`
(`reclaimable`, `own_reclaim_in`); `concurrency/carrier/registry.rs` (`carrier_count`, l. 114).

**Docs.** `docs/internal/runtime/modules/concurrency/injector-and-loans.md` ("`take` skips a task this carrier owns").

**Repro.** `for n in 1 2 4 8 11 12; do AXLE_CARRIERS=$n ./target/debug/axle bench
tests/bench/concurrency/fan_out_scaling/fan_out_scaling.axle; done`.

**What blocks.** If the tier persists, the remedy is to remove carrier 0 from the count. Measured on this bench only: its `main` frame only spawns and waits, which maximizes the idleness of carrier 0; a frame that works does not pay for it.

**Guard.** `fan_out_scaling` at `AXLE_CARRIERS=2` with a ratio for the lone carrier strictly above 1 (the tier must turn red); the take-back tests of `distribute/injector/` still green
(`test_reclaimable_waits_out_the_grace_and_names_the_owner_only`).

**Cost** 🟡 (parallelism of a team of tasks).

**Depends on.** §145, §168, §187.

---

### 168. A team of tasks launched in a burst bunches up, since the carrier reservation 🟡

A persistent team launched in a burst bunches up onto a small number of threads, since the carrier reservation.

**The fact.** Scope: a persistent team launched by `spawn` in a burst, whose N tasks park immediately. A burst followed by `await` distributes correctly. Regression introduced by the carrier reservation (`CarrierPhase::Claimed`, `AtomicPhase::claim`, the relay of `take_from`): before it, the whole team reached the full number of threads.

Measurement (mechanism): with a default pool, the team often reaches only part of the threads; the loaded run degrades. With a number of carriers equal to workers + 1, the bunching is deterministic. The empty fan-out drops when there are several workers per carrier: this is not a gain, it is the symptom.

The experiment that localizes it: an active wait between two `spawn`s of the team removes the bunching as soon as the publications are further apart than the time of a carrier wake-up. The bunching is therefore a race during the launch burst.

What the code foresees: `carrier/deference.rs`, `carrier/load.rs`, `distribute/injector/`: a `Claimed` carrier attracts deference, and `take_from` defers when a peer holds fewer tasks. The measurement says that this is not what happens; reading alone is not enough.

**Where.** `crates/4-runtime/axle_runtime/src/concurrency/carrier/` (`deference.rs`,
`load.rs`); `concurrency/distribute/injector/route.rs` (`take_from`, `pass_on_claim`).

**Docs.** `docs/internal/runtime/modules/concurrency.md`.

**Repro.** `crew_fanout task 0` under the bench `tests/bench/concurrency/crew_fanout`
(line "workers on N/11 OS threads"); `AXLE_CARRIERS=12 ./crew_fanout check` fails today.

**What blocks.** Leads: 1. A reservation cleared by the exit of the wait — *applied*: called in production from `carrier/load.rs` (l. 75, `row.phase.stop_waiting()`, method `AtomicPhase::stop_waiting` of `carrier/deference.rs`, l. 156). 2. A `held` that arrives too late — *applied*: `carrier/load.rs::note_taken` (l. 29), called from the three takes of `distribute/injector/route.rs` (l. 103, 129, 170), hence under the lock of the queue. 3. `Starting` at pool start-up: to be excluded by relaunching after a first fan-out. Lead 3 is not verified (no measurement in this pass).

**Guard.** `crates/6-tools/axle_cli/tests/task_crew_spread.rs` runs the corpus under the watchdog; the exact-placement assertion is armed only under `AXLE_ASSERT_TASK_PLACEMENT`, which is not set in CI: the entry closes the day this variable runs in CI. Exit criterion: `crew_fanout check` green at the default and at `AXLE_CARRIERS=12`, with no gap between the `spawn`s; `spawn_burst check` still green; voxel at its previous level.

**Cost** 🟡 (a persistent team launched in tight bursts; not the frame fork/join).

**Depends on.** §149, §208.

---

### 179. The end of an offload job does not wake a carrier parked on its event queue 🟡

A task waiting for an offload job resumes late, by up to `MAX_PARK`, when its carrier has an armed descriptor.

**The fact.** A task waiting for an offload job is woken by the look of each
turn (`TaskTable::wake_due`), not by the worker. When the carrier has nothing
armed, it waits on the offload condvar (`ParkDoor::OffloadCompletion`) and the end
of the job wakes it. When it has an armed descriptor, it waits on the event queue,
which the condvar does not notify: the task resumes late, by up to
`MAX_PARK`.

**Where.** `crates/4-runtime/axle_runtime/src/concurrency/task/table_wake.rs` ;
`concurrency/coro/offload/` ; `concurrency/coro/idle_park.rs` (`park_idle`, `ParkDoor`).

**Docs.** `docs/internal/runtime/modules/concurrency.md`,
`docs/internal/concurrency/io-reactor.md`.

**Repro.** A launched function that calls `dnsResolve("localhost")` on a carrier that keeps
a socket armed with no traffic; measure the gap between the end of the job and the resumption.

**What blocks.** A wake pushed at the end of the job needs a new mailbox message
carried with the job; `post_wake(handle)` wakes the named task, not those watching it. It can
only be added to the look of each turn, which stays necessary
against the publish-before-register race (`wake_when_settled`).

**Guard.** A carrier test with an armed descriptor and a fast offload: the
wake must fall under `MAX_PARK`.

**Cost** 🟡 (resumption latency of a task waiting for a short job).

**Depends on.** §146, §182.

---

### 180. A task deadline is not removed when the task resumes before it 🟡

A task deadline survives the wake-up by its dependency and switches the task later, where it is parked at that moment.

**The fact.** `task_deadlines` is only removed by `wake_due` (`task/table_wake.rs`) ;
`park_until` (a task's `.timeout(ms)`) and the task arm of `wait_until_deadline`
post `TaskTable::wake_at(deadline, me)` on each turn and never remove the entry
when the handle wakes the task first. The remaining entry later wakes the
task where it is parked at that moment. The wait loops re-check their
predicate: it is a lost switch, never a wrong answer.

**Where.** `crates/4-runtime/axle_runtime/src/concurrency/task/side.rs` (`park_until`) ;
`concurrency/task/table_wake.rs` (`wake_at`) ;
`concurrency/wait/drive.rs` (`wait_until_deadline`).

**Docs.** `docs/internal/concurrency/handle-space.md` (section `park`).

**Repro.** A task does `f.timeout(10000)` on a fast future, then parks on a
channel; ten seconds later it is switched once with nothing to read.

**What blocks.** Removing the entry from `task_deadlines` when the dependency wakes the task, or
keeping it under a key that identifies the wait, not the task.

**Guard.** A test in `task/table_wake.rs`: a task woken by its dependency
is no longer in `task_deadlines`.

**Cost** 🟡 (a spurious switch of a task into another wait; `run_step` counts
it as progress).

**Depends on.** §148.

---

### 208. The injector looks for the oldest task of a carrier by scanning the queue 🟡

Each park of the carrier scans the whole injector queue under its lock: O(N²) on a burst the peers do not take.

**The fact.** Three looks in `concurrency/distribute/injector/route.rs` walk the
whole queue under its lock: `reclaim`, `own_reclaim_in` (the nearest deadline
among its own, on each park), and the scan of a `take` whose entries are
at the back. The per-owner counter (`Queues::owned`) makes the fast exit
"this carrier has nothing here" exact, but not the case where it has entries behind those of
others: the scan stays linear.

**Where.** `crates/4-runtime/axle_runtime/src/concurrency/distribute/injector/route.rs`
(`own_reclaim_in`, `reclaimable`).

**Docs.** `docs/internal/runtime/modules/concurrency.md`.

**What blocks.** The remedy: one queue per owner: the peer that takes only has to
choose a non-empty queue, a cost bounded by the number of carriers. Same shape as §145 ;
the two costs are settled together.

**Guard.** A test that pushes N tasks of one carrier behind those of another and
asserts that `own_reclaim_in` touches only a bounded number of entries (on the model of
`test_churn_without_a_release_keeps_the_queue_bounded` in `wait/list.rs`).

**Cost** 🟡 (each park of the carrier; O(N²) on a burst the peers do not take).

**Depends on.** §145, §149.

---

### 125. `Console::print*` pays one native round trip per call, and the numeric half does not flush like the string half 🔴

Each `Console::print` crosses the native boundary, and the two halves (string and numeric) do not flush in the same way.

**The fact.** The writes of `axle/console.axle` (`puts`, `fputs`, `fflush`) are blocking
native calls, one per `Console::print`. The surface half goes through two
paths: `Console::println("x")` resolves to the `static fn` (crosses the boundary);
`Console::println(42)` (and `i64`, `f64`, `bool`) goes through the codegen builtin which
emits a direct call to `axle_printf_*`. Both block the carrier through two
emission paths that nothing joins.

The cost is attributed the wrong way round: the numeric path flushes on each call
(`write_stream` does `fwrite` then `fflush` on stdout); the string path relies on
the libc buffer, with no sizing that the program names. The throughput depends on
an unwritten setting.

**Where.** `crates/3-codegen/axle_codegen_lowering/src/builtins/print/` (`lower.rs`,
`stream.rs` ; numeric builtin) ; `crates/4-runtime/axle_runtime/axle/console.axle` ;
`crates/4-runtime/axle_runtime/src/ffi/printf.rs` (`write_stream`: `fwrite` then
`fflush` for stdout, on every `axle_printf_*` call).

**Docs.** `docs/internal/runtime/console.md` (section "Surface", l. 55).

**Repro.** `Console::println(42)` in a loop within a task while a sibling task
increments a counter, then the same with `Console::println("x")`; counting the
native calls distinguishes the two paths.

**What blocks.** The remedy: a buffered write for both paths: an
`axle_print_flush` called when the buffer empties, rather than one native call per call.
The builtin and the `static fn` must land on the same mechanism.

**Guard.** An IR test on `Console::println(42)` and `Console::println("x")` requiring the
same buffered call (neither a direct `axle_printf_*` nor `libc_puts`); a test of
`ffi/printf.rs` that counts the `fflush` calls.

**Cost** 🔴 (the most frequent debugging call in the language).

---

### 199. A blocking stream read or write wakes its carrier at each idle slice 🟡

An inactive connection ties up an offload worker that wakes up by slices, on every blocking stream.

**The fact.** So that a `close()` reaches a blocking read or write on all
platforms, the worker waits for availability by slices of `POLL_SLICE_MILLIS`
(`BlockingWait`, `native/net/sys/blocking_wait.rs`) instead of a `recv` / `send` that sleeps
in the kernel. An inactive connection therefore ties up a worker that wakes up
periodically: same cost as §182, extended to every blocking stream.

**Where.** `crates/5-stdlib/axle_stdlib/native/net/sys/mod.rs` (`POLL_SLICE_MILLIS`) ;
`native/net/sys/blocking_wait.rs`.

**Docs.** `docs/internal/stdlib/net.md` (section "Blocking calls leave the carrier").

**What blocks.** The remedy is what §182 closes: an availability awaited by the reactor from the native side,
woken by the abandonment of the socket. The public runtime door for waiting on a handle from Rust
is absent (§182).

**Guard.** A sample that leaves an inactive connection and reads the number of wake-ups of
the worker during the wait (same read door as §139).

**Cost** 🟡 (an offload worker tied up by each inactive connection).

**Depends on.** §182, §183.

---

### 182. A blocking `ServerSocket.accept()` holds an offload worker and wakes by slices 🟡

A synchronous `accept` ties up an offload worker for the whole wait for a client.

**The fact.** The synchronous `accept` runs on an offload worker that waits for
availability by slices of `POLL_SLICE_MILLIS` (`native/net/sys/mod.rs`). A server
waiting for a client holds a worker for the whole wait. This is also what makes
the ceiling of §139 reachable.

**Where.** `crates/5-stdlib/axle_stdlib/native/net/sys/mod.rs` (`POLL_SLICE_MILLIS`).

**Docs.** `docs/internal/stdlib/net.md`.

**What blocks.** The remedy: `accept` as a future of the reactor, awaited from the native side.
No public runtime door exists for waiting on a handle from Rust
(`carrier::axle_await` is internal to the crate).

**Guard.** An `accept` sample that reads the pool occupancy during the wait.

**Cost** 🟡 (a server waiting for a client ties up a worker).

**Depends on.** §139, §199.

---

### 183. A read or write on a socket in blocking mode always takes a worker, a `Vec` and a copy 🟡

A read or write on a blocking socket always takes a worker, a buffer and a copy, even when the bytes are already there.

**The fact.** A non-blocking socket first tries in place (`native/net/stream.rs`);
a socket left in blocking mode goes on each call through an offload worker, an
allocated buffer and a copy into the caller's buffer.

**Where.** `crates/5-stdlib/axle_stdlib/native/net/stream.rs`.

**Docs.** `docs/internal/stdlib/net.md`.

**What blocks.** An in-place attempt needs a non-blocking `recv` / `send` per call
in the seam (`MSG_DONTWAIT`; on Windows, `FIONREAD` or a temporary switch to
non-blocking). The copy stays as long as a task torn down in the middle of a wait can free
the caller's buffer under the worker.

**Guard.** A counter of offload calls per read, at zero for a read that finds
its bytes already there.

**Cost** 🟡.

**Depends on.** §199.

---

### 184. A bounded name resolution costs a worker, a detached thread and a channel 🟢

A bounded name resolution costs a worker, a detached thread, a channel and an allocation per lookup.

**The fact.** `timeout::resolve_with_timeout` (`native/net/timeout.rs`) bounds a
resolution by entrusting it to a detached thread awaited from a worker with a one-shot
channel: two threads and one allocation per lookup.

**Where.** `crates/5-stdlib/axle_stdlib/native/net/timeout.rs`.

**Docs.** `docs/internal/stdlib/net.md` (section "std/net/dns").

**What blocks.** A runtime transfer with a deadline (an offload job that can be abandoned at
the deadline) would make the detached thread unnecessary.

**Guard.** A counter of threads created by `dnsResolve` over a bench of lookups.

**Cost** 🟢 (a DNS resolution with a delay).

---

### 181. A `close()` broadcasts the abandonment to every thread that has an event loop 🟡

A concurrent `close()` broadcasts the abandonment to every thread with an event loop, for lack of knowing which carrier armed the operation.

**The fact.** When `close()` finds the descriptor shared by an operation in flight, it
posts the socket to the mailbox of each registered thread and wakes each reactor
(`concurrency/coro/io_abandon.rs`), for lack of knowing which carrier armed it. The purge of the
last release (`purge_retired`) goes through the same mailboxes.

**Where.** `crates/4-runtime/axle_runtime/src/concurrency/coro/io_abandon.rs` ;
`crates/5-stdlib/axle_stdlib/native/net/sys/sock.rs` (`Sock::abandon`).

**Docs.** `docs/internal/concurrency/io-reactor.md` (section "A close from another thread").

**What blocks.** The remedy: a per-socket record of the carrier that armed it, on the reactor side,
so as to post only to it. See also §188 (socket index → keys, next to that
of the reactor).

**Guard.** A counter of reactor wake-ups per `close()`, read by a test of the `io_poller`
contract.

**Cost** 🟡 (one broadcast per `close()` concerned; grows with the number of carriers).

---

### 187. The carrier pool size ignores a cgroup CPU quota 🟡

The carrier pool is sized on the process affinity and ignores a cgroup's `cpu.max` quota.

**The fact.** `host/cpu_count.rs` reads the process affinity (`sched_getaffinity`,
`GetProcessAffinityMask`) but not `cpu.max`. In a container whose quota is
below the visible CPUs, the pool starts more carriers than the quota can run.
The ceiling `MAX_CARRIER_COUNT` exists; the sizing rule has no quota.

**Where.** `crates/4-runtime/axle_runtime/src/host/cpu_count.rs` ;
`crates/4-runtime/axle_runtime/src/concurrency/carrier/registry.rs` (`carrier_count`,
the only reader of the count).

**Docs.** `docs/internal/runtime/modules/concurrency.md`.

**What blocks.** Reading `cpu.max` from a runtime module without `std` at that place:
a `std`-less file read is needed in the host seam.

**Guard.** A unit test of the `cpu.max` parsing (`max 100000`, `200000 100000`),
and the rule that takes the minimum.

**Cost** 🟡 (containers with a quota; the carriers compete for slices).

---

## Memory, measurement and binary

### 95. No measurement of heap drift over time 🟢

No measurement of heap drift over time exists: only a peak on a short run is read.

**The fact.** The `#[global_allocator]` slot is taken by `global_alloc::LibcAlloc`, so
that there is only one allocator for the whole process (a block that crosses the
FFI boundary between two allocators is a mismatched free). The recyclers (`string_cache`,
`shared_cache`) change how often libc is called without changing the allocator.
Nothing in the tree records the RSS over time: no benchmark reads more than a peak
on a short run, and a peak is not a drift.

**Where.** `crates/4-runtime/axle_runtime/src/mem/heap/global_alloc.rs` (`LibcAlloc`,
installed by `#[global_allocator]` in `src/lib.rs`, l. 86).

**What blocks.** Constraint: every answer keeps a single allocator for the process:
placing jemalloc in `#[global_allocator]` leaves the `malloc` emitted by codegen on libc and
reopens the mismatched free.

**Guard (to create).** `crates/4-runtime/axle_runtime/tests/allocator_stability.rs`: a
load with a stable distribution, RSS sampled over time, a drift ceiling
(the file does not exist in the tree).

**Cost** 🟢 (to measure; no known hot path).

---

### 6.9 The floor of a binary: what remains after weaning off `std` 🟡

The floor of a binary rests on a few edges to `std`: nothing moves before the last one.

**The fact.** The floor is held by `panic = "immediate-abort"` on the four
archives, which removes the panic report from `std`. The measurement is done per **object** and
not per archive: `axle_stdlib` embeds `polling`, `ring`, `rustls` and `axle_reactor`,
whose edges to `std` are not its own. Nothing moves before the last
edge: a fix that removes a few of them is measured on the list, not on the size.

Status per object, **stale as of 20 November 2026**: it said "`axle_runtime` has zero edges to
`std`, `axle_stdlib` too". The `nm -u` survey of the archives in `target/release` finds some
(`std::thread::local::panic_access_error`, `std::panicking::panic_count`, and more than a hundred edges
to `core::panicking` / `alloc::raw_vec`). And the floor of ordinary archives has a root
that is not an edge of our code: the `.eh_frame` of `std` / `core` / `alloc` keep
`rust_eh_personality`, which brings back the panic reporter. Measurements, bisection and plan:
`runtime-conversion.md` §757.
`axle_reactor`, `polling`, `axle_tls` / `rustls` carry the remaining edges. The ratchet
`std-in-runtime-leaf` holds the runtime, without an allowlist; it will come to the stdlib when
the list falls.

Remaining edges on the `axle_runtime` side: `alloc::{handle_alloc_error,
raw_vec::handle_error, RawVec::grow_one}`, reached from any growth of
`Vec` / `String` / `HashMap`. Closing it requires fallible `no_std` containers,
concentrated in `concurrency/`. And `alloc::sync::Arc::drop_slow`, genuinely shared
between threads (`OffloadSlot`, `Pool`, `os_thread::Payload`).

Live constraint: the `const` `thread_local!` without a destructor (`TASKS` and
the like) is in eager storage and its accessor is infallible. The edge
`std::thread::local::panic_access_error` reopens if the `R` of a `LocalKey::with` carries a
niche that the optimiser cannot discharge. Chosen exit: `Option<R>` at the
accessor.

The hand-written reactor is not a size lever: removing it from the archives
leaves the binary identical, its code is already dropped by `/OPT:REF`. A hand-written
`no_std` epoll/IOCP is a distant prerequisite of `no_std`, never an answer to size.

**Where.** `tools/scripts/build-libs.sh` ; `tools/perf/std_edges.sh` ;
`crates/7-dev/axle_internal_lint/src/passes/no_std_in_runtime_leaf.rs`.

**Docs.** `docs/internal/runtime/tree.md` (section "The `no_std` seam", l. 75).

**Repro.** Rebuilding `-p axle_runtime` alone makes any mutation proof
silently inoperative: the link resolves everything from `axle_stdlib.lib`, which embeds
its own copy of the runtime object. The minimum is `-p axle_runtime -p axle_stdlib`.

**What blocks.** Three reasons to stay in Rust, unrelated to the platform:
- Windows UTF-16: `env` and `argv` keep a Rust seam; Axle does not marshal UTF-16.
- The C layout aggregate (`posix_spawn_file_actions_t`, `STARTUPINFOW`): Axle cannot
  build `char *const argv[]`; this is what pins the spawn in Rust.
- Mutable global state: the level threshold of `system/log.rs`. The language has no
  writable global (open entry of `features.md`).

Two runtime sides flagged and not filled: `register_io` has no C-ABI spelling
(so the async of `net/` stays in Rust), and a `Future` computed on an offload worker
cannot produce its value in Axle.

`os_env` is not the seam of `env`: the seam is bounded to ASCII names read
before a second thread exists (`setenv` frees the string a reader holds;
the `axle_internal_lint` `env-read-is-not-primed` holds the precondition). The
`getProperty` / `setProperty` surface is arbitrary and carries a writer: it requires its
own seam, with a lock or a documented snapshot model. Design decision.

**Guard.** `check_staticlib_set_is_complete.sh` and the ratchet `std-in-runtime-leaf`.
Seams verified only at compile time: `concurrency/sync/platform/unix.rs`,
`ffi/fs_shims/`, `ffi/os_env.rs`: `check_platform_cross.sh` runs a `cargo check`, not
an execution. The unix-non-Linux fallback is reached by no gate.

**Cost** 🟡 (binary size; execution time is not at issue).

---

---

---

### 356. `huge_calloc` forcibly populates a mapping that `calloc` would leave lazy 🟡

**Cost** 🟡 (visible on a VM, where each nested page-table violation is expensive).

**The fact.** `__axle_runtime_huge_alloc` and `__axle_runtime_huge_calloc` apply the
same chain of hints (`MADV_HUGEPAGE`, then `MADV_POPULATE_WRITE`, then a manual
prefault). For `huge_calloc`, this writes ahead the pages that the kernel would have supplied
zeroed at the first write: a 64 MiB table of which only a part is written pays 64 MiB
of pages and RSS, where libc's `calloc` (or Rust's `vec![0; n]`) pays only
for what is touched.

**Where.** `crates/4-runtime/axle_runtime/src/mem/heap/memory.rs` (`mmap_aligned`) and
`crates/4-runtime/axle_runtime/src/mem/heap/huge_pages.rs` (`apply_huge_hints`).

**Docs.** `docs/internal/memory/tiers/huge-alloc.md`.

**What blocks.** A measurement on the bench machine (Debian, KVM, THP in `madvise`): the
current choice was made for programs that fill the whole table, and nothing here
runs outside WSL, whose kernel and memory are not those of the VM. Repro to
measure: `gather_sweep` (fills everything) and a program that allocates 64 MiB with `calloc` and
touches only 1 MiB of it, with and without `MADV_POPULATE_WRITE`, through `perf stat -e
page-faults,task-clock`.

**Guard.** To write: the Linux bench above, before touching the policy.

**Depends on.** None.

---

### 358. A frame buffer weighs on the stack of a recursive function 🟢

**Cost** 🟢 (no correctness regression as long as the recursion stays shallow).

**The fact.** A `new T[k]` confined to its frame takes up to `STACK_ALLOC_BYTES_MAX`
(32 KiB) of stack per activation of the function, where the heap block took none.
A recursive function that holds such a buffer consumes that stack at each level; on a
thread whose stack is small (a task on a pooled stack), the admissible depth drops.
The ceiling is the one `T[N]` already accepts, but a `malloc` written by the author announced
a heap block.

**Where.** `crates/2-sema/axle_sema_passes/src/hir_passes/memory/escape/frame_confinement.rs`
(`stamp_frame_confinement`), `crates/0-base/axle_hir/src/expr/memory/new_array.rs`
(`HirNewArray::frame_region_bytes`), `crates/0-base/axle_common/src/limits.rs`
(`STACK_ALLOC_BYTES_MAX`).

**Docs.** `docs/internal/memory/tiers/dynamic-arrays.md` §"The frame-resident buffer".

**What blocks.** A ceiling specific to this case, lower than that of arrays, or a
refusal in a function that calls itself, requires a measurement of the real depth of
programs and a fact "this function is recursive" that sema already computes
for `self_tail_call`.

**Guard.** To write: a recursive sample of depth 10,000 whose frame holds a
32 KiB buffer, which must stay green.

**Depends on.** None.

### 359. The growth of `ArrayList` clones the guard of its copy into each inlined call 🟡

**Cost** 🟡 (one more bounds trap per inlined site; no effect on correctness).

**The fact.** `ArrayList.__growTo` copies `self.len` elements into a buffer of `newCap`
elements; `array_idioms` turns it into a `memcpy` preceded by a range guard (`bulk.shorter`)
because no fact bounds `len` by `newCap`. Since the growth is inlined into
`add` and `reserve`, this guard exists in every inlined site: `sort_int` at O1 carries 3 traps
instead of 2, and `graph_bfs_hashset` carries 7 at O2 against 6 at O1 (LLVM inlines `add` at
several sites).

At `-O3` the module of `dijkstra_heap` weighs 791 lines against 664 at `-O2` and carries 8
traps against 6: the same duplication, one site more.

**Where.** `crates/5-stdlib/axle_stdlib/axle/collections/arraylist.axle` (`__growTo`),
`crates/6-tools/axle_cli/tests/integration/ir_floor_table.rs`.

**Docs.** `docs/internal/stdlib/collections.md` §"Where growth lives".

**Repro.** `axle build tests/bench/graphs/graph_bfs_hashset/graph_bfs_hashset.axle
--emit=llvm -O 2`, count `@axle_panic_oob`.

**What blocks.** A fact "`len <= cap`" stamped on the fields of the list, or a
growth written as `realloc`.

**Guard.** `test_bench_ir_traps_never_grow_from_o1_to_o2`: remove the exemption of
`graph_bfs_hashset` once the guard is gone.

**Depends on.** No open entry.

### 360. The bounds of `main` in `dijkstra_heap` survive `-O3` 🟡

**Cost** 🟡 (six `axle_panic_oob` traps remain in the graph-building pass,
outside the heap loops).

**The fact.** `off[u + 1]`, `adj[slot]`, `wgt[slot]` and `dist[node]` carry a bounds guard
although `u` and `v` are `% N` remainders of an unsigned integer (`urem i32 …
500000` in the IR) and the arrays have a constant size. The interval domain
knows `[0, N)` for the remainder, but does not link `N` to the size of the array
(`i32[500001]`) when `N` is a local variable initialised to a constant.
`slot = off[u] + cursor[u]` is bounded by no fact: it is a sum of two
reads.

**Where.** `hir_analyses/bounds/range` (propagation of a local constant to the size
of an array), `hir_analyses/bounds/relational` (the link `slot < M`).

**Docs.** `docs/internal/sema/analyses/value-range.md`.

**Repro.** `axle build tests/bench/graphs/dijkstra_heap/dijkstra_heap.axle --emit=llvm
-O 3 -o out.ll`, count `@axle_panic_oob` in `main`.

**What blocks.** `slot` requires the CSR invariant (`off` increasing, `off[u] + cursor[u] <
off[u + 1] <= M`), which no domain expresses; the guards on `u` only require
that `N` be propagated as a constant into the size.

**Guard.** `dijkstra_heap` in `ir_floor_table.rs`: the floor of traps goes down.

**Depends on.** §315, §273.

### 368. A trait applied or generic keeps its `switch` per site 🟡

The shared dispatcher covers a **non-applied** trait: `shared_trait_call`
synthesises one function per `(trait, method)` and the sites call it, so the
`switch` is emitted only once. Two forms remain, and a cost of form:

- **Applied trait** (`Source<i32>`) and **generic trait used bare**: the
  dispatcher would have to be keyed by the arguments, since the signature of each arm
  depends on the instantiation; these sites keep the `switch` inline, at the call
  as at the release.
- **The `switch` itself**: once per pair, it compares the tag against one
  declarer at a time. On a trait with a hundred classes (`Widget`), an
  indirect call through a dense table would replace these comparisons and their code,
  beyond a threshold still to be chosen (`axle_common::limits` holds none for this today).

**Where**: `crates/2-sema/axle_sema_passes/src/hir_passes/dispatch/shared_trait_call.rs`,
`crates/3-codegen/axle_codegen_lowering/src/expr/trait_dispatch.rs`.

**Docs**: `docs/internal/codegen/pipeline/dispatch/routing.md` ("One switch per
`(trait, method)`, not per site").

**Guard**: to write: an IR test that counts the `trait.case` labels of a
method called on an applied trait (the `switch` must stay unique per
pair) and the module size on a large application; an applied trait that would go back to
inline `switch` for all its methods must be readable in `--emit=llvm`.

**Cost** 🟡 (module size and backend time).

**Depends on**: §6.8.

## Evidence and context

*Survey of 2026-10-24, on `target/debug/axle.exe` rebuilt after the rework of
sema and codegen. The paths and identifiers of each entry were reread against
the tree; a time or size measurement cited above is a dated survey, not
replayed here, unless the "Replayed" table says otherwise.*

### Replayed on the IR or on the spec

| id | Command | Result |
|---|---|---|
| `§323`, `§304` | `OptLevel::pass_pipeline_spec` (`crates/3-codegen/axle_codegen/src/compiler/machine_level.rs:124`) | `-O1` = `always-inline,inline,mem2reg,sroa,early-cse,simplifycfg` ; test `pass_pipeline_spec_canonicalises_at_o1` present |
| `§310` | `OptLevel::pass_pipeline_tail` (`machine_level.rs:138`) | `-O3` alone carries `REVECTORISE_TAIL` |
| `§324` | `axle build tests/bench/simd/simd_sort/simd_sort.axle -O 3 --emit=llvm` | `llvm.fma.v8f64` present (2 occurrences): the wide form remains a generic `fma` |
| `§325` | `axle build tests/bench/strings/append/append.axle -O 3 --emit=llvm` | 0 occurrences of `buffer_realloc` |
| `§328` | `axle build tests/bench/algorithms/exception_chain/exception_chain.axle -O 3 --emit=llvm` | `tail call … @calloc(i64 1, i64 16)` in `leaf` |

### Verdict per entry

The verdict "confirmed in the code" means: the described mechanism is readable at
the place cited, the identifiers exist, and the named guard exists.

| id | Verdict | Evidence |
|---|---|---|
| `§306` | open | `range/remainder.rs`, `range/narrow.rs`, `range/callees.rs` present; the four `remainder_*` samples and their readers `remainder_index_ir.rs`, `return_summary_ir.rs` exist; `abs_idiom` is in `hir_passes/numeric/`; no `ashr` rewrite of `floorDiv`. |
| `§304` | open | `announce_arg_range` (`expr/args.rs:141`) emits the `assume`s; the `-O1` spec has no InstCombine, no CVP, no GVN. |
| `§212`, `§213` | open | `field_edges` (`invariant_solve.rs:123`) queries "each ordered pair of field terms": neither constant nor product. `invariant/static_lengths.rs` covers the array with a declared length. |
| `§6.8` | open | The blockers `NoRecognisedLengthAccessor`, `NoUpperRelation`, `LoopContainsCall`, `BoundNotLoopInvariant`, `ObligationNeverPosed` exist (`bounds_redundancy/miss.rs`, `bounds_dom/sig.rs`, `range/place.rs`); `length/len_source.rs` and `length/field_len/` present. |
| `§6.0` | open | `range` and `!range` are missing: the inkwell 0.10.0 sources contain no `ConstantRange` attribute. |
| `§6.3` | open | `optimization/metadata/dereferenceable_md.rs`; `mem/field.rs::attach_dereferenceable`. |
| `§6.2` | open | `metadata/tbaa/plan.rs`; `AliasTag::of` reads sema's `AccessBytes` verdict (`tbaa/tree.rs:338`). |
| `§308` | open | `AccessBytes::Reinterpreted => AliasTag::None` (`tbaa/tree.rs`); `access_bytes` is in `hir_analyses/layout/access_bytes.rs`; `projected_from` returns `Reinterpreted` for a raw-pointer receiver. |
| `§309` | open, narrowed | `loop_bounds_hoist/stable_callees.rs`, `callee_stores.rs`, `run.rs::callee_of`; samples `loop_hoist_method_call*.axle`, `loop_hoist_callee_stores.axle` and `loop_hoist_method_call_ir.rs` present. The five remainders of the card hold. |
| `§312` | open | `float_to_int` (`expr/casts.rs:204`) emits `llvm.fptosi.sat.iN.fM` for `floorToInt`, `truncToInt`, `ceilToInt`, `round`. |
| `§315` | open | `carry.rs::narrowing_fit` writes `SignedValue` only if the interval fits in the window of the target (`test_narrowing_fit_withdraws_its_own_stale_verdict`). |
| `§316` | open | The aggregate parameters arrive as a first-class value (`functions/declare.rs`); `HirParameter` carries no write fact. |
| `§317` | open | `FpMode::Contract` sets only `contract` (`intrinsics/fast_math.rs:15-28`, doc of `flags_for`). |
| `§319` | open | No "pure release" stamp in `axle_hir`; `emit_valued_terminator` (`exit/clean.rs`) is the sole exit of `main`. |
| `§322` | open | `field_tag`: "the middle is the scalar leaf of the field, so the access can still alias a scalar access of the same type" (`tbaa/tree.rs:161-187`). |
| `§324` | open | `RuntimeKernel::of` (`vector_builtins/runtime_kernel.rs:28`) covers four forms; `lower_fma` calls `RuntimeKernel::for_fma` (`fma.rs:72`). Measurement above. |
| `§325` | open | Measurement above; `realloc_idiom/mod.rs:120`: `!program.is_stdlib_build \|\| body_stays_in_this_compilation(...)`. |
| `§328` | open | `ctor_init.rs:68` refuses `has_base`; `read::class::needs_zero_init` (`policy.rs:37`); measurement above. |
| `§330` | open | `simd_dispatch/cpu_features.rs` selects only the explicit kernels (`CpuLevel { Baseline, V2, V3, V4 }`); no function multiversioning. |
| `§119` | open | `RefcountAtomicity` (`axle_hir_core/src/verdict/memory/refcount_atomicity.rs`) is read for the counters, not for the choice of allocator; samples `shared_rc_thread_local_no_spawn.axle` and `_spawn_escapes.axle`. |
| `§185` | open | `current_or_mint` mints "unconditionally at the first switch" (`mem/arena/slot.rs:191-205`); `slot_of` l. 217. |
| `§6.1` | open | `escape/owned_graph.rs` (gate shared by `owned_stack` and `owned_arena`): a child with a destructor blocks promotion (`test_non_leaf_child_blocks_promotion`, `test_child_with_a_destructor_keeps_the_heap_and_the_finalizer`). |
| `§672` | open | `escape/owned_arena.rs`: only an inlined container (`CtorDisposition::InlinedAtSite`) is admitted; `test_unspliced_container_registers_its_destructor_and_keeps_its_child_on_the_heap`. |
| `§6.1b` | open | `ARENA_RESET_TO_MARK` cited by codegen, `axle_arena_reset` without a call; `legacy_cursor` in `mem/arena/chunk.rs:55`, reset to zero by `bump.rs:209,283`. |
| `§271` | open | Proof by class (`thread_locality/`). |
| `§217` | open | `shared_alloc_fold_keeps_noalias_ir.rs` exists; `axle_shared_alloc` stays outside the fold. |
| `§272` | open | `hir_passes/memory/ptr_offset.rs` and `axle_codegen/tests/ptr_offset_ir.rs` present. |
| `§6.11` | open, gate corrected | The native fold is guarded by `-O ≥ 2` (`runs_optimiser`), host target and allocation counting off (`compiler/fold.rs:71-75`); `import_ir_as_available_externally` (`axle_codegen_llvm_kernel/src/module/fold/link.rs:114`). |
| `§6.4` | open | `limits.rs:205,210`: `STACK_ARRAY_MAX_COUNT = 64`, `STACK_ARRAY_BYTES_THRESHOLD = 512`; `reduce.rs` recognises only `Add`; `structural.md:35`: no DSE pass. |
| `§5.8` | open | `self_tail_call/`, `licm/`, `redundancy/cse/`, `numeric/peephole.rs` present. |
| `§15.9` | open | Unguarded index, as stated. |
| `§6.5` | open | `construct_into` (`alloc/heap.rs:153`), `stamp_type_id` (l. 265), `bind_enum_payload` (`expr/match_enum.rs:71`), `entry_slot` (`alloc/stack.rs:27`). |
| `§6.10` | open | `slots_for` (`field_layout/slots.rs:123`); test `test_run_leaves_both_ends_of_an_inheritance_edge_as_declared`; sample `inherited_field_write_survives_the_return.axle`. |
| `§186` | open | `build_by_trait` (`axle_sema_facts/src/call/resolution/trait_rows.rs:53`) runs at every `TraitRows::of`. No cache. |
| `§269` | open | `inline_decision.rs:103,181`: the only frequency channel is `Heat::Cold`. |
| `§125` | open | `write_stream` does `fwrite` then `fflush` for stdout (`ffi/printf.rs:251-272`); `console.axle` binds `puts`, `fputs`, `fflush`. |
| `§145` | open | `Injector { queues: Mutex<Queues>, queued: AtomicUsize }` (`injector/mod.rs:190-198`). |
| `§146` | open | `Completion::Broadcast` → `notify_all`; `Pool::has_pending` reads `in_flight` (`offload/pool.rs:53-96,236`). |
| `§148` | open | `loan.rs::take_back` (l. 161); measurements not replayed. |
| `§149` | open | `route.rs::reclaimable` (l. 135), `own_reclaim_in` (l. 243), `carrier_count` (`registry.rs:114`); test `test_reclaimable_waits_out_the_grace_and_names_the_owner_only`. |
| `§168` | open | `AtomicPhase::stop_waiting` (`deference.rs:156`), `note_taken` (`load.rs:29`); `task_crew_spread.rs`. |
| `§179` | open | `table_wake.rs`, `idle_park.rs`, `offload/` present. |
| `§180` | open | `TaskTable::wake_at` only does a `push` into `task_deadlines` (`table_wake.rs:25-28`); `park_until` (`side.rs:141`). |
| `§181` | open | `io_abandon.rs`: the `close()` posts to each thread mailbox. |
| `§182`, `§199` | open | `POLL_SLICE_MILLIS = 50` (`net/sys/mod.rs:179`); `BlockingWait` (`sys/blocking_wait.rs`). |
| `§183`, `§184` | open | `net/stream.rs`, `net/timeout.rs` present. |
| `§187` | open | `host/cpu_count.rs:158`: "A cgroup's CPU bandwidth quota is not read". |
| `§208` | open | `route.rs::own_reclaim_in` (l. 243), `reclaimable_in` (l. 278). |
| `§95` | open | `#[global_allocator]` (`lib.rs:86`); `tests/allocator_stability.rs` does not exist, as stated. |
| `§6.9` | open | `tools/scripts/build-libs.sh`, `tools/perf/std_edges.sh`, `no_std_in_runtime_leaf.rs` present. |
| `§356` | open | `__axle_runtime_huge_calloc` → `mmap_aligned(total, true)` → `apply_huge_hints` (`huge_pages.rs:34`), which chains `MADV_HUGEPAGE`, `MADV_POPULATE_WRITE`, manual prefault. |
| `§358` | open | `HirNewArray::frame_region_bytes` (`axle_hir/src/expr/memory/new_array.rs:35`); `stamp_frame_confinement`. |
| `§359` | open | `__growTo` (`arraylist.axle:138`); budget `graph_bfs_hashset`: 5 traps at `-O1`, 5 at `-O2` (`ir_floor_table.rs:110`). |
| `§360` | open | `dijkstra_heap` in `ir_floor_table.rs`; measurement not replayed. |
| `§361` | open | `trait_dispatch::lower` (`expr/trait_dispatch.rs:43`) builds a `TagSwitch` per site; measurement not replayed. |

### Context of the moves

| Before | Now |
|---|---|
| `axle_codegen_lowering/src/builtins/print.rs` | `axle_codegen_lowering/src/builtins/print/` (`lower.rs`, `stream.rs`, `coerce.rs`) |
| `axle_codegen_lowering/src/labels.rs` | `axle_codegen_lowering/src/labels/` (one family per file; `LL_HASH_SEED_LO` in `labels/aggregates.rs`) |
| `has_runtime_kernel`, `fma_needs_runtime_kernel` | `RuntimeKernel::of`, `RuntimeKernel::for_fma` (`vector_builtins/runtime_kernel.rs`) |
| `import_bitcode_as_available_externally` | `import_ir_as_available_externally` (`axle_codegen_llvm_kernel/src/module/fold/link.rs`) |
| `apply_huge_hints` in `memory.rs` | `mem/heap/huge_pages.rs` |
| `field_layout/mod.rs::slots_for` | `field_layout/slots.rs::slots_for` |
| `HirCastExpr::set_narrowing_fit` (public) | doors `settle_value_fit` (`range`) and `refine_width_fit` (`width_stamp`) |

The index line for `§326` no longer had a section: it has been removed.

## Stdlib — algorithms and surface

### 395 — `ArrayList.removeAt` reallocates the whole buffer on every removal

Each `removeAt` does `new T[self.cap]` (zero-initialising the whole buffer) + copies the `len` elements + abandons the old buffer. A removal loop during traversal pays n allocations and n copies — O(n²) where an in-place left shift is O(n) in total. The comment justifies the copy by the risk of double-releasing the last element, but the in-place remedy already exists in the same stdlib: `HashMap.remove` / `HashSet.remove` hand the responsibility to the slot with `unsafe { releaseSlot(self.keys, slot) }`. A left shift + `releaseSlot(self.data, self.len - 1)` on the vacated slot gives the same reference uniqueness without allocation.

**Where**: `crates/5-stdlib/axle_stdlib/axle/collections/arraylist.axle` (`removeAt`).

**Docs**: `docs/internal/stdlib/collections.md`.

**Repro**: 100,000 elements, `while (list.size() > 0) { list.removeAt(0); }` —
100,000 allocations of `cap` slots instead of a single buffer.

**Cost**: 🟡 occasional (bulk removal is the filter's use case).

**Depends on**: the `releaseSlot` pattern is already consumed in pure Axle in the two other collections — no sema change expected, to confirm when writing the shift.

---

### 396 — `indexOf` / `lastIndexOf` are naive O(n·m) scans, and `charAt(i)` is O(n)

`__byteIndexOf`, `__stringLastIndexOf`, `contains` and `replace` scan byte by byte without a skip heuristic: the worst case (`s = "aaa…b"`, `sub =
"aaab"`) is O(n·m). And `__charByteIndex` re-walks the string from byte 0 to locate the i-th character: a `charAt(i)` loop is O(n²). The runtime already exposes an O(1) prefix count per call; what is missing is a "cursor" equivalent on the surface for character traversals.

**Where**: `crates/5-stdlib/axle_stdlib/axle/text/text.axle` (`__byteIndexOf`, `__stringLastIndexOf`, `__charByteIndex`).

**Docs**: `docs/internal/stdlib/text.md`.

**Cost**: 🟡 occasional (test corpora are small; the cost shows up on long texts).

**Depends on**: a skip table (bad-character) can be written in pure Axle (an `i32[]` of 256); the traversal cursor needs a surface decision (a `CharCursor` class, or a raw index already returned by an existing method).

---

## Audit: software rendering of a game engine (2026-11-11)

Noted while optimising the tracer and the display of a voxel game, with `axle 0.20.0` (the release on the PATH, `-O 3
--codegen-units 1`). Each entry has its bench in `tests/bench/game_numerics/`, in four languages with identical output.

> **To reconfirm:** the IR cited is that of release 0.20.0; none of these entries has been re-read on the dev compiler.

Times of the five benches added that day (best of 5, ms, Ryzen 9 9900X):

| Bench | Axle | C | C++ | Rust | Axle / C |
|---|---|---|---|---|---|
| `display_compose` | 561 | 410 | 405 | 595 | 1,37 |
| `sparse_fill` | 353 | 279 | 278 | 373 | 1,27 |
| `gap_dda` | 796 | 740 | 742 | 791 | 1,08 |
| `shaft_march` | 643 | 682 | 681 | 695 | 0,94 |
| `hit_record` | 441 | 495 | 495 | 496 | 0,89 |

What the table says: where Axle loses, Rust loses as much (both check their indices); returning a 72-byte record by value (`hit_record`) is **not** a cost, Axle is ahead there.

### 640. An image stencil keeps a trap per load when the index is not the counter 🔴

**Cost** 🔴 (the display loop: 21 loads per pixel, 921,600 pixels, every frame).

**The fact.** `LumenPost.composeWords` reads, per pixel, fifteen floats of the image (`hdr[at]`, `hdr[at ± 3]`, `hdr[at ± row]`, and their two channel neighbours) and six of the bloom level (`lv1[rowA + k]`, `lv1[rowB + k]`). `at` is a carried variable (`at = at + 3` at the end of the turn), `row`, `rowA`, `rowB` are invariant over the inner loop, `k` is `clamp((x >> 1) + 1, hw) * 3`. None of these indices is the counter `x`: each keeps its `icmp ult` + `br` to `axle_panic_oob`. The older form, a bilinear helper (`pkAcross`), showed twelve of them in a row in its IR, one per load, all against the same invariant length.

**Measure.** `tests/bench/game_numerics/display_compose`: 561 ms against 405 ms in C (1,37×), 595 ms in Rust. `sparse_fill` (four-corner interpolation, same computed indices): 353 against 279. `bicubic_sample` and `probe_trilinear` are of the same family.

**Missing fact.** (1) Recognise a hand-written induction variable (`at = at0 + 3 * x`) as affine in the counter, so that `loop_bounds_hoist` (§309) can set its precondition on `at ± c`; (2) bound `base + clamp(e, n) * c` by `base + (n - 1) * c` without looking at `e`; (3) group the guards on one array within one iteration into a single guard on the largest index.

(2) is delivered for the form the language writes: `e.min(hi).max(lo)` (or the reverse order) on `i32` / `i64` carries an extremum fact on the call, which the range analysis and the relational analysis read. The index is then bounded by `hi` as soon as a dominating guard links `hi` to the length (`relational_min_bound_covered.axle`, read by `relational_bound_ir.rs`). Remaining for (2): a `clamp` written as a user helper (`clamp(e, hw)`) does not carry the fact until it is written as `min` / `max`, and neither does a `min` / `max` in an embedded stdlib body (the fact is not serialised in the metadata).

**What blocks.** (1) requires an analysis of recurrences (the variable is assigned, not declared by the loop); (3) changes the index reported by the trap, hence the message.

**Guard.** An IR test on `display_compose.axle`: the inner loop no longer has a call to `axle_panic_oob`.

**Measure (a voxel game, 2026-11-12).** Re-read on the dev compiler (`0.20.0-dev`, `cc52237` then `9dff274`, `-O 3 --codegen-units 1`); the "to reconfirm" caveat of the section header does not apply to this entry. `composeWords`: 34 guards at `-O0` as in the raw `-O3` IR (sema does not remove any
of them), 26 in the body of the inner loop after the pipeline. `SkyGrid.look`: 24 loads, 24 guards at `-O0`, in the raw IR and after the pipeline. Loop body per pixel of `Frame.fill`: 104 guards, including 40 in the inlined `LumenSparse.blendNear` (per corner: `keys[g]`, then three on `place`, three on `light`, three on `fog`). `Tracer.trace`: 12 guards of its own, 41 after inlining, 37 in the marching loop; a step through a cached section pays three of them (`gaps[base + i]`, `cache[base + i]`, `kinds[s]`), and `Tracer.resolve`, called at each section crossed, seven out of seven arrays (four indexed by the same `slot`, three by the same `at`). `Atlas.texel`: seven, including four on `texRect[r]`, `[r + 1]`, `[r + 2]`, `[r + 3]`.

The dominant form is the triplet of a `Vec3` stored flat: `a[3g]`, `a[3g + 1]`, `a[3g + 2]`, three guards against the same length. The indices already carry `mul nuw nsw` and `add nuw nsw`; LLVM does not fold them away because they are emitted in increasing order, where no guard dominates a guard that implies it. Experiment (`9dff274`, `-O 3`): the same reading written in decreasing order (`a[3g + 2]` first), after a guard that bounds `g` by zero, keeps **one** trap instead of three. Point (3) of the missing fact therefore reduces, for a block of reads with no effect between them, to an emission order: the guard of the largest index first. Without a lower bound on `g` (an arbitrary `i64`), the order is not enough: `3g + 2 < len` does not exclude `3g` being negative in LLVM's eyes.

**Depends on.** §309, §6.8, §566.

### 546. `x as i32` on a bounded float stays a `fptosi.sat` 🟡

**Cost** 🟡 (seven conversions per pixel in the display, three per step in a ray traversal).

**The fact.** `(min(max(x, 0.0), 1.0) * 65536.0 + 0.5) as i32` emits `llvm.fptosi.sat.i32.f32`: the conversion, an unordered comparison and a select for NaN and overflow, whereas the operand is in `[0,5 ; 65536,5]` by construction. The floor written by hand (`let i = v as i32; if ((i as f32) > v) { i - 1 }`) pays the same before its own comparison. `§312` describes the 64-bit variant of `floorToInt()`; `optimisations.md` notes that `fptosi.sat` is not lowered to `fptosi` "when the operand is bounded" without saying who bounds it.

**Missing fact.** A float range on the result of `min` / `max` / `saturate` / `clamp` with constant bounds, propagated through `*` and `+` by constants, which allows a bare `fptosi`.

**Guard.** An IR test: `(saturate(x) * 255.0 + 0.5) as i32` does not contain `fptosi.sat`.

**Measure (a voxel game, 2026-11-12).** Re-read on the dev compiler (`9dff274`, `-O 3`). The module contains no bare `fptosi`: 123 `fptosi.sat.i32.f32`, 181 `fptosi.sat.i32.f64`, 95 `fptosi.sat.i64.f64`, 12 `fptosi.sat.i64.f32`. Per displayed pixel, `composeWords` keeps four of them (the tone-table index, bounded by `max(…, 0.0)` and a threshold, and the three indices of `pkWordIndex`, bounded by `min(max(x, 0.0), 1.0)`). Per ray, `Tracer.trace` carries ten: three at entry, three in the box skip of the marching loop (the floor written by hand, see §312), four in the model-element loop; `Atlas.texel` two (`(u / 16 * w) as i32`, bounded afterwards by two comparisons). Per dithered pixel, `LumenRng.next` pays one `fptosi.sat.i64.f64` followed by a `sitofp` for the fractional part of an `f64` which equals `(u >>> 11) * 2^-53 + frame * step`, hence positive and small by construction: twice per pixel in `fill`, four times in `trace`.

**Depends on.** §312.

### 547. A by-value struct helper is not inlined in the per-pixel loop 🟡

**Cost** 🟡 (two calls per pixel).

**The fact.** `pkAcross(buf : f32[], w : i32, rows : PostRows, u : f32) : Vec3` (three fields in `PostRows`, a body of about forty lines, twelve loads) was called twice per pixel from `composeWords` and remained a `call fastcc` in the `-O 3` IR: the aggregate `%T.PostRows` was passed by value, the `{ float, float, float }` result came back through `extractvalue`. The loop rewritten without the helper (columns carried along the row) went from 39 ms to 17 ms per frame together with the other changes of the same batch; the share of the call was not isolated.

**Missing fact.** The inlining cost of a body dominated by bounds guards is inflated by those guards (§6.8): a helper of twelve loads "weighs" more than twenty-four blocks. Either the cost ignores the trap blocks, or an annotation says at the site that the loop is hot.

**Guard.** An IR test on a bilinear helper called twice in a loop: no `call` in the loop at `-O 3`.

**Measure (a voxel game, 2026-11-12).** Re-read on the dev compiler (`9dff274`, `-O 3
--codegen-units 1`). `call fastcc`s remain in hot loops: `Tracer.resolve` (262 lines of IR including seven trap blocks, no aggregate parameter) is called from the marching loop of `Tracer.trace` at each section crossed, so almost at each turn of a sky ray, and returns its six results through fields of `self` that the caller reads back straight away (five `load` after the call); `Atlas.texel` (139 lines, seven trap blocks) has three sites in `trace`; `pkBilinear` (twelve trap blocks) remains a call in two loops of the display (the general path, not `composeWords`); `Frame.waterBlend` (19 trap blocks) receives a `SparseCorners` of twelve fields by value, twice per non-flat pixel. The case of `resolve` shows that the by-value struct is not necessary for the refusal: a body of fifty source lines, with no aggregate, remains a call.

> **To reconfirm:** the reason LLVM's inliner gives for `resolve` and `texel` (cost at the threshold, or size of the caller) was not read in its remarks.

The language already has the "annotation" half of the missing fact: `@inline(always)` (`docs/internal/language/declarations.md`), which sema's journal itself proposes ("mark the function `inline` to ask anyway"). The game does not write it anywhere; its effect on these four functions has not been tried. What remains specific to this entry is the cost inflated by the trap blocks.

**Depends on.** §316, §6.8.

## Memory footprint of the compiler

### §561 — An AST `Statement` weighs 384 bytes and an `ExpressionKind` 112: every node pays for its largest variant 🟡

**The fact.** AST nodes are enums whose variants are stored inline. A `Statement` has the size of its widest variant, and so does an `ExpressionKind`, and every node — a `break`, a literal — pays that maximum. On a project of three crates, parsing is the largest memory consumer before sema, and the tree stays allocated until the end of the analysis.

**Repro.** `mem::size_of::<Statement>()` and `mem::size_of::<ExpressionKind>()` in a test of `axle_ast`; `axle build --verbose` on a project with dependencies, `parse` lines.

**Where.** `crates/0-base/axle_ast/src/statement.rs` (`StatementKind`), `crates/0-base/axle_ast/src/expression/mod.rs` (`ExpressionKind`).

**Leads.**
1. Put behind a `Box` the payload of the wide and rare variants (`TryCatch`, `ForLoop`, `Match`, `Lambda`, `New`), so that the current node falls to the size of a pointer plus its tag.
2. Measure the dominant variant before choosing: a wide and frequent variant is split, it is not boxed.

**Guard.** `test_expression_node_stays_within_its_size_ceiling` exists for `Expression`; the same ceiling for `Statement`, lowered by the change. The parser and formatter tests are unchanged.

**Cost** 🟡 (memory only; parsing itself is short).

---

### §562 — Each codegen unit adds about thirty MB to the peak of a build 🟡

**The fact.** A split build launches one unit per available core. Each unit has its own LLVM context, its module and its copy of the stdlib bodies it reaches. Measured on a set of three crates: one unit, 365 MB peak and 5,1 s; two, 378 MB and 4,2 s; four, 440 MB and 3,5 s; eight, 578 MB and 2,9 s. Time follows the number of units, and so does memory.

**Repro.** `axle build --verbose --codegen-units N` for N in 1, 2, 4, 8: read the `emit+link` and `total` lines.

**Where.** `crates/3-codegen/axle_codegen_lowering/src/units.rs` (`unit_count_for`),
`crates/3-codegen/axle_codegen/src/compiler/emit.rs` (`emit_split_binary`).

**Docs.** `docs/internal/codegen/binary/codegen-units.md` (« The stdlib merge is paid per
unit »).

**Leads.**
1. A manifest setting or a variable that bounds the units on a machine with little memory; the current default chooses time.
2. Reduce the fixed cost of a unit: know which part of the thirty MB is the folded stdlib module and which is backend state, before touching anything.

**Guard.** The corpus run at several unit counts (`--ignored` sweep).

**Cost** 🟡 (a trade-off, not a defect: for the user to decide).

---

## IR audit: a voxel game, render loop (2026-11-12)

Reading of the LLVM IR that the compiler produces for a voxel game, function by function, over the loops that carry the image: the ray traversal (`Tracer.trace`, `resolve`, `Atlas.texel`), the per-pixel fill (`Frame.fill` and `trace`, inlined into `Frame.runRange`), the workers (`PixelWorker.*`), the baked light (`Bake.sample`), the display (`LumenPost.composeWords`) and the sky (`SkyGrid.look`). Nothing there is timed: these are findings of shape, counted in the IR.

**Compiler.** `axle 0.20.0-dev (cc52237)` for the first emission (`target/debug/axle.exe`), then `axle 0.20.0-dev (9dff274)` after a rebuild of the compiler during the session: the counts below were re-read on the second. The `axle 0.20.0` release on the PATH gives the same shapes for everything cited (the same 41 traps in `Tracer.trace`, the same 5 `atomicrmw` in `Bake.sample`, the same size of `Light.copyNibble`).

**Commands**, from the folder of the game:

```sh
axle build -O 3 --codegen-units 1 --emit llvm     -o o3.ll     # 59 MB, 21 to 27 s
axle build -O 3 --codegen-units 1 --emit llvm-raw -o o3raw.ll  # 13 MB, 8 s
axle build -O 0 --codegen-units 1 --emit llvm     -o o0.ll     # 15 MB, 4 s
axle build -O 3 --codegen-units 1 --emit decisions -o o3.decisions
```

then `llvm-extract --func=…` and `opt -passes='print<loops>'` (LLVM 21) to count per loop.

**The module in numbers.** Calls to `axle_panic_oob`: 3 663 at `-O0`, 3 179 in the raw `-O3` IR (sema removes 13 % of them), 5 212 after the pipeline (inlining copies them). 485 functions survive `-O3`. No bare `fptosi` in the module: 123 `fptosi.sat.i32.f32`, 181 `fptosi.sat.i32.f64`, 95 `fptosi.sat.i64.f64`. No floating division guard. No reference-count operation in the ray traversal nor in the per-pixel loop itself.

**Ranking by estimated cost.** (1) §565, the atomic pair of a `Shared` alias in the baked light: sixteen locked operations per sample on a word that twelve threads write. (2) The measurement added to `optimisations.md` §2.3: `unroll.count 8` set at each level of a nest of four loops makes `Light.copyNibble` (17 lines of source) 1,5 MB of code, 46 % of the program's text. (3) The measurements added to §640: 104 guards in the per-pixel loop body, of which 85 are a member of a triplet `a[3g]`, `a[3g + 1]`, `a[3g + 2]`. (4) The measurements added to §546 and §312 (saturating conversions), §547 and §316 (calls and aggregates), §322 (reloads of `i32` fields). (5) §566, the length load that remains in the loop.

### 565. A local alias of a `Shared<T>` field keeps its atomic inc/dec pair at every turn, although `self` holds the object 🔴

**Cost** 🔴 (the game's baked light: eight pairs per sample, on a counter that all the render threads write; not timed).

**The fact.** `Bake.cellAt` begins with `let v : Shared<View> = self.view;` then reads five fields of `v`. The method is `self` (not `mut self`), stores `v` nowhere and passes it to no call that retains it. Inlined into the eight-turn loop of `Bake.sample`, it gives per turn:

```llvm
  %f.load.i = load ptr, ptr %0, align 8, !tbaa !19, !align !96, !noundef !8
  %rc.inc.null.i = icmp eq ptr %f.load.i, null
  br i1 %rc.inc.null.i, label %rc.inc.cont.i, label %rc.inc.do.i
rc.inc.do.i:
  %rc.strong.gep.i = getelementptr inbounds i8, ptr %f.load.i, i64 -16
  %rc.inc.i = atomicrmw add ptr %rc.strong.gep.i, i32 1 monotonic, align 4
  %rc.inc.ovf.i = icmp eq i32 %rc.inc.i, -1
  br i1 %rc.inc.ovf.i, label %rc.inc.ovf.panic.i, label %rc.inc.do.rc.inc.cont_crit_edge.i
rc.inc.do.rc.inc.cont_crit_edge.i:
  %f.load1.pre.i = load ptr, ptr %0, align 8, !tbaa !19      ; the field is reloaded after the inc
  …
  %rc.dec.i = atomicrmw sub ptr %rc.strong.gep27.i, i32 1 release, align 4
  %rc.dec.at_most_last.i = icmp ult i32 %rc.dec.i, 2
```

that is one `atomicrmw add` and one `atomicrmw sub` (four exit sites), a null test, an overflow test, a "last holder" test, an underflow test, and the destruction path (`View::__dtor`, `axle_shared_cache_free`) inlined into the loop. Sixteen locked operations per call of `sample`. The counted word is at `-16` from the object pointer, so less than 64 bytes from its first fields: each thread that reads `view.colCx`, `view.colCz`, `view.colLive` (at `+24`, `+32`, `+40`, read by `Tracer.resolve` at each section crossed) probably shares the cache line that the pair writes.

> **To reconfirm:** the alignment of the shared block, hence whether the counter and the first fields are on the same cache line; and the actual frequency of `sample` per frame (it is called per recomputed face point, once or nine times per face, not per pixel).

The direct form (`self.view.colLive[slot]`, without a local) takes no such count: `Tracer.resolve`, which reads the same fields through `self.view.…`, has not a single `atomicrmw`. `BakeKernel.runRange` carries two `atomicrmw` in a loop of depth 4; the baked light writes the same alias in six methods, but which of them is inlined into it has not been traced back.

**Repro.** Two threads, one class reached by both, a `self` method:

```axle
class Bake {
    pub view : Shared<View>;
    pub fn cellAt(self, x : i32) : i32 {
        let v : Shared<View> = self.view;
        if (x >= v.side) { return -1; }
        return v.cells[x];
    }
}
```

called in a loop of `worker(bake : Bake, n : i32)` launched by `Thread::run` and by `main`. `-O 3 --emit llvm`: three `atomicrmw` in the loop of `worker`. With `if (x >= self.view.side) { return -1; } return self.view.cells[x];`: none. With the alias read once only (`let v = self.view; return v.cells[x];`): two, whereas `features.md` §508 says that `refcount_pair_is_net_zero` removes the pair of an alias read exactly once.

**Missing fact.** "The source place of the alias is stable for the lifetime of the alias": `self` not `mut`, a field that the scope does not reassign, no call that receives `self` as `mut`. Under this fact the alias is a borrow and does not count. It is the local fact that §508 has already decided for the
call-site side of a `Shared` parameter (« argument stable during the call: a local, a
parameter or `self` »).

**What blocks.** The current rule counts the reads of the alias instead of proving the stability of its source, and the `--emit decisions` journal carries no verdict on this pair (§567): one cannot read why it stays. Another thread may reassign the field during the life of the alias; the direct form has exactly the same exposure and the compiler already emits it without a count, so the alias need not be more careful than it, but the argument has to be written before the pair is removed.

**Guard.** The repro as `compile_pass`, read by an IR test: no `atomicrmw` in the loop of `worker`. As a control, the same body where the field is reassigned between the alias and its last read keeps its pair.

**Depends on.** `features.md` §508, §6.4 (which notes this elimination as "low gain"), §271, §217.

### 566. The length load of an array stays in the loop behind the first guard 🟢

**Cost** 🟢 (one load per guard, folded into the comparison; not measured).

**The fact.** An index guard compares against `load i64, ptr %arr - 8`, without `!invariant.load`: the header is written after the allocation, and the marking would have let LLVM propagate the zero of `calloc` across its writes. When the array is invariant in the loop, this load leaves the loop only if it is certain to run at each turn, and any store that LLVM does not prove disjoint forces a reload. Now every guard that precedes it in the body is an exit (`br` to `axle_panic_oob`), and the data pointer is not `dereferenceable` at `-8`: LICM can neither prove it executed, nor speculate it. In the inner loop of `LumenPost.composeWords`, where the five arrays are locals bound before the loop, the length of `hdr` is hoisted (its first access opens the body) and those of `lv1`, `tone`, `grain`, `out` and `word` are reloaded at each pixel. In the marching loop of `Tracer.trace`, three per step (`gaps`, `cache`, `kinds`, all three locals bound before the loop):

```llvm
if.then524:
  %add539 = add i64 %base.1, %sext538
  %idx.len542 = load i64, ptr %idx.len.gep541, align 8, !range !17
  %idx.bounds.cmp543.not = icmp ult i64 %add539, %idx.len542
  br i1 %idx.bounds.cmp543.not, label %idx.bounds.ok545, label %idx.bounds.panic544, !prof !18
```

In the body of the per-pixel loop of `Frame.fill`: 35 length loads for 104 guards.

**Missing fact.** The length of an array held by a local or a parameter is a value of the binding: load it once where the binding dominates the loop, and compare against that value.

**What blocks.** The header lives at a negative offset from the data pointer, which `dereferenceable` does not express; and the early load reads the header of an array that the loop may never access.

> **To reconfirm:** that a null array is a legal value of a local of type `T[]` (the array field loads carry `!noundef` without `!nonnull`); if so, the early load requires a proof of non-nullness.

**Guard.** An IR test: a loop that reads two local arrays through computed indices has no header `load` in its body.

**Depends on.** §640, §6.3.

## IR audit: the `game_numerics` group at `-O0`, `-O1` and `-O3` (2026-11-12)

Reading of the LLVM IR of the nineteen benches of `tests/bench/game_numerics/`, emitted by the dev compiler (`0.21.0-dev`, branch `fixeThings`, `--emit=llvm --codegen-units 1`, default target `x86-64-v2`) at the three levels, plus the raw `-O3` IR (`--emit=llvm-raw`) to separate what sema removes from what LLVM removes. No timing was taken in this pass: the counts are counts of instructions and sites.

Call sites to `axle_panic_oob` (a bounds guard that survived):

| Bench | `-O0` | raw `-O3` | `-O1` | `-O3` |
|---|---|---|---|---|
| `astar_grid` | 45 | 16 | 13 | 10 |
| `bicubic_sample` | 2 | 1 | 8 | 0 |
| `display_compose` | 43 | 34 | 34 | 15 |
| `gap_dda` | 29 | 18 | 19 | 13 |
| `ggx_brdf` | 14 | 10 | 9 | 0 |
| `nbody_f64` | 39 | 0 | 0 | 0 |
| `particles_grid` | 64 | 12 | 9 | 6 |
| `pcg_montecarlo` | 1 | 1 | 1 | 0 |
| `probe_trilinear` | 9 | 8 | 8 | 8 |
| `sh9_irradiance` | 23 | 9 | 9 | 9 |
| `shaft_march` | 10 | 9 | 8 | 5 |
| `sparse_fill` | 36 | 31 | 27 | 5 |
| `tonemap_srgb` | 5 | 0 | 0 | 0 |
| `voxel_dda` | 2 | 1 | 1 | 1 |
| **total** | **322** | **150** | **146** | **72** |

`fbm_noise`, `hit_record`, `mat4_chain`, `quat_slerp` and `trig_poly` index no array in their loop: zero guards at all levels.

What the table says: sema removes 172 guards out of 322, `-O0` benefits from none of them (§568), the `-O1` pipeline removes almost no more (four), and `-O3` removes a further 78 that sema could have proved (§569).

**What the audit confirms, without a new entry.**

- **§640, stencil guards.** `gap_dda`: `boxSum` reads eight elements of a prefix table through indices `(y * 129 + z) * 129 + x`; the loop unrolled by four carries 32 guards and 32 `sext`, one per load. `sh9_irradiance`: `shBasis` writes `b[0]` to `b[8]` in an `f32[]` received as a parameter, nine guards in increasing order, so none dominates another. `shaft_march`: the four preconditions hoisted from an unrolled block compare the same counter to 720, 718, 716 then 714, from the loosest to the strictest; the last alone would suffice.
- **§546, `fptosi.sat`.** No bare `fptosi` in the 19 modules: 29 `fptosi.sat.i32.f32`, 61 `fptosi.sat.i64.f32` and 6 `fptosi.sat.i64.f64` at `-O3`. `particles_grid` carries 72 of them in a single block (the checksum unrolled by eight, nine conversions per particle); this loop remains scalar. The floor written by hand (`ifloor`) costs five instructions per call (`fptosi.sat`, `sitofp`, `fcmp`, `sext`, `add`) in `fbm_noise`, `trig_poly`, `bicubic_sample`.
- **§547, helpers not inlined.** At `-O3` four calls remain in hot loops: `trilinear` (`probe_trilinear`, three calls per turn with the same seven arguments except the channel, eight loads and three guards each), `shBasis` (`sh9_irradiance`, two sites), `pickOpen` (`astar_grid`), `Walker.walk` (`gap_dda`). None takes an aggregate by value. At `-O1` these are joined by `row4` (`bicubic_sample`, four calls), `M4.mul` (`mat4_chain`, three), `Quat.nlerp` (`quat_slerp`, three), `Frame.kin` (`sparse_fill`, four) and `Tracer.plain` (`hit_record`, two).
- **§309, trap exit and vectoriser.** Per-pixel loops that keep a trap remain scalar: `display_compose` (15 trap branches in the inner loop), `particles_grid` (20), `voxel_dda` (8), `astar_grid` (10).
- **§315, `i32` index.** A computed `i32` index is extended by `sext` before each `gep`: 42 in `gap_dda` at `-O3`, 20 in `particles_grid`, 14 in `astar_grid`. After a successful guard the index is positive, but the `sext` is computed before the branch because the trap takes it as an argument.
- **§317, floating flags.** The 1 928 floating operations of the `-O3` modules carry `contract` and nothing else. None becomes a `fmuladd`: the base target has no FMA (§330). The floating reductions (`sum += amp * noise` in `fbm_noise`, the pairwise accumulation of `nbody_f64`) remain scalar, which is the intended semantics.
- **§330, base target.** All the vector code is 128-bit (`<4 x float>`, `<2 x double>`, `<2 x i64>`). `shaft_march` builds its vectors from 264 scalar loads and 264 `insertelement` (no `gather` at this level): the module goes from 431 instructions at `-O1` to 1 523 at `-O3`.

**At parity, nothing to fix on the compiler side.** `fbm_noise`, `trig_poly`, `pcg_montecarlo`, `hit_record`, `mat4_chain` and `quat_slerp` are fully inlined into `main` at `-O3`, without guard or call; what remains scalar there is so by floating-point semantics.

### 568. At `-O0`, the bounds guards that sema proved are emitted anyway 🟢

**Cost** 🟢 (development builds; no effect at `-O1` and above).

**The fact.** `nbody_f64` indexes ten arrays of 1,024 elements through counters `for (i of 0..N)` with `N = 1024`. The sema journal says `range applied(StaticRangeBelowLength)` for the 39 accesses, and the raw `-O3` IR contains no guard. The `-O0` IR contains 39: `icmp uge i64 %zext, 1024` then a branch to `axle_panic_oob`, for an index that the loop bounds on the previous line. Across the group, 172 of the 322 `-O0` guards are in this case (`particles_grid` 64 against 12, `astar_grid` 45 against 16, `tonemap_srgb` 5 against 0).

> **To reconfirm:** the survey does not say whether the bounds analyses are not running at `-O0`, or whether the verdict is computed and ignored at emission.

**Missing fact.** The verdict of a guard proved by a static interval is a proof, not an optimisation: the access cannot leave the array, at any level.

**What blocks.** If the analyses are classed `Optimise`, running them at `-O0` lengthens the development build; one must measure what the `range` pass alone costs.

**Guard.** An IR test: `nbody_f64.axle` at `-O0` contains no call to `axle_panic_oob`.

### 569. A masked or affine index in two counters keeps its guard up to `-O3` 🟡

**Cost** 🟡 (78 guards across the group, paid at `-O1` and in any build where the pipeline does not duplicate the loop).

**The fact.** `ggx_brdf` keeps ten guards in the raw IR, nine at `-O1`, zero at `-O3`. The three forms:

```axle
vecs[i * 9 + m * 3 + 2]          // i in 0..SETS, m in 0..3, vecs of length SETS * 9
vecs[s * 9 + 8]                  // s = i & 4095
rough[((i >> 12) & 15) as i32]   // rough of length 16
```

All three are intervals with constant bounds: a product and a sum of bounded counters, a mask. LLVM proves them at `-O3`, so the information is in the program; sema does not follow it, and `-O1` does not recover it. The same gap on `sparse_fill` (31 raw guards, 27 at `-O1`, 5 at `-O3`), `display_compose` (34, 34, 15) and `particles_grid` (12, 9, 6).

**Missing fact.** The interval of an `x & c` (`[0, c]` for positive `c`), and that of an affine combination of several loop counters with constant bounds, propagated to the index.

**Guard.** An IR test: `ggx_brdf.axle` in raw IR (`--emit=llvm-raw`) contains no call to `axle_panic_oob`.

**Depends on.** §640, §309.

### 570. `x.sqrt()` on an `f32` goes through a stdlib function, on an `f64` through the intrinsic 🟢

**Cost** 🟢 (one call per root at `-O0`; at `-O1` and above the inliner folds it).

**The fact.** At `-O0`, eleven benches call `__axle_stdlib_math___f32Sqrt` (17 sites across the group: `display_compose` 3, `tonemap_srgb` 3, `ggx_brdf` 2, `quat_slerp` 2, `sh9_irradiance` 2, `sparse_fill` 2, and one in `particles_grid`, `shaft_march`, `voxel_dda`), a function whose body is `llvm.sqrt.f32`. `nbody_f64` and `pcg_montecarlo`, which take the root of an `f64`, call `llvm.sqrt.f64` directly. Two lowerings for one method, depending on the width.

**Missing fact.** The lowering of `sqrt` to an intrinsic for `f32`, where it exists for `f64`.

**Guard.** An IR test: a program that calls `x.sqrt()` on an `f32` at `-O0` contains `llvm.sqrt.f32` and no call to `__axle_stdlib_math___f32Sqrt`.

### 571. A float proved positive does not give a positive index once converted 🟡

**Cost** 🟡 (`probe_trilinear`: three guards per call of `trilinear`, nine per sample, forty million samples).

**The fact.** `x = unit(h) * 47.0` with `unit(h) = ((h >> 8) as f32) * 2^-24` is positive by construction: the IR says so itself (`uitofp nneg`). `cell(x)` converts it and bounds it from above, and the `-O3` IR annotates the result `range(i32 -2147483648, 47)`: the upper bound is known, the lower bound is not. The eight guards of `probe_trilinear` survive at every level (8 in raw IR, 8 at `-O1`, 8 at `-O3`) although the index `((iz * 48 + iy) * 48 + ix) * 3` lies in `[0, 331 775]`.

**Missing fact.** The sign of a float (a conversion from an unsigned integer, a product by a positive constant, a `max(x, 0.0)`) carried over to the result of `as i32`. This is the same float interval domain as §546, read through the bounds instead of the conversion.

**Guard.** An IR test: `probe_trilinear.axle` at `-O3` contains no call to `axle_panic_oob`.

**Depends on.** §546, §640.

### What the mathematical surface becomes (same audit, 2026-11-12)

The `game_numerics` benches write their transcendentals by hand (it is their rule), so they do not show what `x.sin()` costs. Surveyed separately: 54 probe programs, one per method of `std::numeric::math` and per width (`f32`, `f64`), each applying the method to an array of 4 096 elements in a loop, compiled at `-O 3 --codegen-units 1` on the default target, IR and assembly read.

| Family | `f64` | `f32` |
|---|---|---|
| `sqrt`, `abs`, `floor`, `ceil`, `trunc` | intrinsic, vectorised (`<2 x double>`) | intrinsic, vectorised (`<4 x float>`, `sqrtps`) |
| `min`, `max`, `sign` | `fcmp` + `select`, vectorised | same |
| `sin` `cos` `tan` `asin` `acos` `atan` `sinh` `cosh` `tanh` `exp` `ln` `log2` `log10` `pow` | `llvm.<op>.v2f64`, then two libm calls per vector | `llvm.<op>.v4f64`: four `sinf` calls per vector since the `f32` methods bind the single-precision routine |
| `cbrt` | `cbrt` call, scalar loop | double `cbrt` call, scalar loop |
| `round`, `floorToInt`, `ceilToInt`, `truncToInt` | `fptosi.sat.i64.f64`, scalar loop | `fpext` then `fptosi.sat.i64.f64`, scalar loop |

What already works: LLVM recognises the libm symbols and turns them into intrinsics, and the five exact operations (`sqrt`, `fabs`, `floor`, `ceil`, `trunc`) give one instruction per vector at both widths. Everything else is below.

### 574. A "vectorised" transcendental falls back to scalar libm calls: no vector maths library 🔴

**Cost** 🔴 (any loop of trigonometry, exponential or logarithm: the vectoriser says yes, the machine executes one call per lane, plus the extractions and insertions).

**The fact.** The probe `a[i].sin()` on an `f64[]` produces `llvm.sin.v2f64` in a loop marked vectorised. The assembly of this loop contains four `call sin` (two vectors per turn, two lanes each): for lack of a vector routine, the code generator undoes the vector, calls the scalar libm lane by lane and rebuilds it. The same finding for the fourteen transcendental methods. The gain from vectorisation is nil and its real cost (the `insertelement` and `extractelement`, the registers saved around the calls) is paid.

**Missing fact.** Vector kernels for `sin`, `cos`, `tan`, `exp`, `ln`, `log2`, `pow`, `atan` (four `f32` lanes, two `f64` lanes, and the wide variants that the runtime's CPU dispatch already selects for its SIMD kernels), and their declaration to LLVM as vector variants of the scalar functions, so that the vectoriser calls the kernel instead of building a vector it will undo. `tests/bench/game_numerics/trig_poly` already contains the polynomials (Cephes, Cody-Waite reduction) written in Axle.

**What exists.** The full path for `sin` and `cos` on four `f32` lanes (`docs/internal/simd/cpu-dispatch.md`, "How a loop reaches a kernel"): sema stamps the method call, codegen calls the routine with the list of its kernels in an `@float(fast)` function, the compiler folds the kernels into the module, LLVM's vectoriser calls them and the tail of the pipeline merges them into the loop. Guards:
`test_fast_f32_sine_loop_holds_the_vector_kernel_inline` and its witness in
`crates/6-tools/axle_cli/tests/codegen_emission_guards.rs`, and
`tests/samples/compile_pass/simd/float_fast_vector_sine.axle`.

**What remains.**

- **From `-O1`, via the sema rewrite.** The path above depends on LLVM's vectoriser, hence on `-O2`. The pass `hir_passes::loops::auto_vectorize` must accept `a[i].sin()` as a leaf of `d[i] = <expr>` (function `@float(fast)`, lane count capped at those a kernel covers), emit it as a vector operation of the HIR, and codegen transcribes it into a direct call of the kernel. The folding of the kernels (`Compiler::vector_kernels`) is today conditioned on `runs_optimiser`: to be opened at `-O1`, where `always-inline` is already in the pipeline. Guard: the same loop, read at `-O1`, contains the vector arithmetic.
- **The rest of the family**: `tan`, `asin`, `acos`, `atan`, `exp`, `ln`, `log2`, `log10`, `pow`, `sinh`, `cosh`, `tanh`, `cbrt`. One line in `axle_hir_core::VectorMath` and one kernel in `vmath.rs` each.
- **The other forms**: two `f64` lanes, then eight `f32` lanes and four `f64` lanes on an AVX2 target (the lowerer already filters the lanes by `SimdCapabilities::max_lane_bits`).
- **A direct call to `libm::sinf`** receives no kernel: the stamp is set at method resolution, not on the binding.
- **Outside `@float(fast)`** nothing changes: the precision of a kernel is not that of libm, and a loop would compute its vector turns and its scalar remainder with two roundings.

**Depends on.** §330, §324.

### 575. Single-instruction operations have no name in the language: `fma`, `copysign`, `clamp`, rotations, bit counting 🟡

**Cost** 🟡 (what a program writes by hand instead: comparisons, shift loops, a separate multiplication and addition).

**The fact.** The table of primitive methods (`crates/0-base/axle_hir_core/src/tables/primitive_methods.rs`) offers, for numbers: `sqrt`, `cbrt`, `pow`, `exp`, the logarithms, the trigonometry, `floor`, `ceil`, `trunc`, `round`, the three `…ToInt` conversions, `abs`, `sign`, `min`, `max`, and the predicates `isNaN`, `isFinite`, `isInfinite`. It does not have:

| Missing | LLVM intrinsic | x86 instruction |
|---|---|---|
| `a.mulAdd(b, c)` / `fma` | `llvm.fmuladd`, `llvm.fma` | `vfmadd` (v3 level) |
| `x.copySign(y)` | `llvm.copysign` | `andps` / `orps` |
| `x.clamp(lo, hi)`, `saturate` | `llvm.maxnum` + `llvm.minnum` | `maxss` + `minss` |
| `x.fract()`, `x.mod(y)` | `llvm.floor`, `frem` | `roundss` + `subss` |
| `x.powi(n)` | `llvm.powi` | multiplications |
| `x.exp2()`, `hypot` as a method | `llvm.exp2` | |
| `n.countOnes()` | `llvm.ctpop` | `popcnt` |
| `n.leadingZeros()`, `trailingZeros()` | `llvm.ctlz`, `llvm.cttz` | `lzcnt`, `tzcnt` |
| `n.rotateLeft(k)`, `rotateRight(k)` | `llvm.fshl`, `llvm.fshr` | `rol`, `ror` |
| `n.byteSwap()` | `llvm.bswap` | `bswap` |
| `a.addSaturating(b)`, `subSaturating` | `llvm.sadd.sat`, `llvm.uadd.sat` | `paddsw` on a vector |

The benches show it implicitly: `minf`, `maxf`, `clampi`, `lerp`, `ifloor` are user functions there, and `ifloor` costs five instructions where `x.floor()` followed by a conversion costs two. LLVM sometimes recognises the idiom (15 `llvm.umin`, 12 `llvm.smax`, 10 `llvm.abs`, 4 `llvm.ctpop` appear at `-O3`), not always, and never at `-O0`.

**Missing fact.** The methods, lowered to intrinsics by sema's table (`IntrinsicLowering`), with a range on the result of `clamp` / `saturate` (what §546 requires).

**Guard.** One IR test per method: the expected intrinsic is in the module, at `-O0` included.

**Depends on.** §546, §570.

### 577. `@float(fast)` does not enable reciprocal estimates: `x / sqrt(y)` stays a root and a division 🟡

**Cost** 🟡 (the normalisation of a vector or a quaternion, per element).

**The fact.** A function annotated `@float(fast)` does receive the `fast` flags (a reduction `s = s + a[i] * a[i]` is vectorised there, which it is not under `contract`). But `b[i] = a[i] / (a[i] * a[i] + 1.0).sqrt()` keeps `llvm.sqrt.f32` followed by a `fdiv fast`: the function does not carry the `reciprocal-estimates` attribute, without which LLVM uses neither `rsqrtps` nor `rcpps` with their Newton step, even when the flags allow it there.

A second gap in the same loop: the call carries `contract`, not `fast` (`tail call contract float @llvm.sqrt.f32`). The method comes from the stdlib, compiled under `contract`, and keeps its flags once folded into a `fast` caller. The normalisation loop is moreover not vectorised (three scalar `llvm.sqrt.f32`).

**Missing fact.** (1) The function attribute that allows the estimates (reciprocal square root and division, scalar and vector) on a `@float(fast)` function; (2) the caller's flags on a mathematical method lowered to an intrinsic, instead of those of the module that defines it.

**What blocks.** The estimate followed by a Newton step is not correctly rounded; this is exactly what `@float(fast)` announces, but it has to be said on its page.

**Guard.** An assembler test: the normalisation loop under `@float(fast)` contains `rsqrtps` and no `sqrtps` nor `divps`.

**Depends on.** §317.

### 578. `cbrt` is a scalar libm call that blocks the vectorisation of its loop 🟢

**Cost** 🟢 (rare in practice; the cost is that of the whole loop, which stays scalar).

**The fact.** The probe `a[i].cbrt()` keeps a `call cbrt` (or `cbrtf`) in a scalar loop at both widths. LLVM has no intrinsic for the cube root, so nothing vectorises it. `math::sinCos` remains two calls (`sin` then `cos`), which `optimisations.md` 5.7 already notes.

**Missing fact.** A `cbrt` kernel (scalar and vector) in the family of §574, and `llvm.sincos` for the pair.

**Guard.** An IR test: the loop of `a[i].cbrt()` is vectorised.

**Depends on.** §574.

---

### 643. An index `base + i` whose `base` does not move in the loop is taken for a scattered access 🟡

**Cost** 🟡 (code size and compile time; no wrong result).

**The fact.** `axle_sema_facts::place::index::classify` answers `Scattered` for any local that is not the counter. A local declared before the loop and never written inside it does not move, however: `level[row + lx]` with `row` computed above is a sequential traversal. The loop receives `Boost(RANDOM_ACCESS_UNROLL_FACTOR)` although nothing is scattered.

```axle
let row : i32 = base * 16;
for (lx of 0..16) {
    out[cell + lx] = level[row + lx];
}
```

**Repro.** `axle build f.axle -O1 --emit=llvm-raw`: the loop carries `llvm.loop.unroll.count`, `i32 8`.

**Missing fact.** The set of locals that the body writes or declares. A local outside this set is `Invariant`. `hir_passes/loops/licm/invariance.rs` (`LoopDeps`) and `hir_analyses/arithmetic/loop_invariant_divisor.rs` (`assigned_locals`) already compute this set, each on its own.

**Where.** `crates/2-sema/axle_sema_facts/src/place/index.rs`, read by
`hir_analyses/loops/loop_unroll/random_access.rs` and
`hir_passes/loops/gather_prefetch/recognise.rs`.

**Guard.** An IR test next to `gather_unroll_boost_ir.rs`: a loop `base + i` does not carry the factor, and the histogram loop keeps it.

---

### 644. Almost all functions carry `inlinehint`: the IR doubles at `-O2` through folding 🟡

**Cost** 🟡 (time of `llvm-opt` and `obj-emit`, binary size).

**The fact.** On a large program, 2149 functions out of 2529 carry `inlinehint` in the raw IR. The threshold `INLINE_HINT_STMT_THRESHOLD` (extended size of at most 32 instructions) covers almost all functions, so the hint no longer distinguishes anything: it raises LLVM's inliner threshold everywhere.

| | Functions | Instructions |
|---|---|---|
| Raw IR | 2529 | ~179 000 |
| IR after `-O2` | 529 | ~203 000 |

The largest bodies after folding are constructors and start-up routines of 4 000 to 8 000 instructions.

**Repro.** `axle build -O2 --emit=llvm-raw`, then count the `attributes` that carry `inlinehint`; `--emit=llvm` and sort the functions by number of instructions.

**Missing fact.** An indication reserved for the bodies that gain from being folded (small ones, or called from a single site), and nothing on the others. To be measured on the benches before changing the threshold: folding is also what makes the accessors disappear.

**Where.** `crates/2-sema/axle_sema_passes/src/hir_analyses/dispatch/inline_decision.rs`,
`axle_common::limits::INLINE_HINT_STMT_THRESHOLD`.

**Docs.** `docs/internal/sema/analyses/tail-call-inline.md`.

**Guard.** The floors of `ir_floor_table.rs` and the run times of the benches.

## §668 to §672 — The arena as soon as it is safe

A whole game emits no arena allocation at `-O1` nor at `-O3`. The design, the rules to relax, those to keep and the proof of each phase are in [`audit/proposals/memory/arena-placement.md`](../audit/proposals/memory/arena-placement.md).

| id | Phase | Guard |
|---|---|---|
| `§668` | base: an arena local receives no release; a closure that captures an arena local makes it escape; doc drifts | sema test of the release, sample of the capture |
| `§669` | the call position that lends (`OwnershipFacts::lends_arg`) disqualifies neither an arena loop nor a frame array | tests `loop_arena_scope` and `frame_confinement`, each with its control that keeps the guard |
| `§671` | a finalizer per arena array whose elements are released; it copies the release walk of the elements (overwritten slot, `Trait[]`), and `element_reclaim` / `reclaim_proof` refuse an arena buffer | sample that counts the `drop()` calls of the elements |
| `§672` | an arena container built by a constructor call (neither inlined nor with leaf children) keeps its children owned in the arena; the inlined case is done (`escape/owned_arena.rs`) | test `escape/owned_arena`, balanced sample |

**Cost**: 🔴 on any code that allocates temporaries in a loop.

## §674 — A small object returned then released by the caller goes through the heap

`World.update` returns a fresh `StreamReport` that the caller reads then releases: one `malloc` and one `free` per frame. This is not the arena: the value leaves the function that creates it; it is a placement in the caller's frame (return slot, `sret`).

**Guard**: an IR test where the call emits neither `malloc` nor `free` for the result, and a balanced sample.

**Cost**: 🟡 per call in a frame loop.

## §798 to §803 — What the HIR/IR reading of a voxel game left after the widening of `factory_inline`

Surveyed on a voxel game at `-O0`, `-O1` and `-O3`. Each line has its reproduction attempt and the guard that would hold it; none is fixed.

| id | Subject | Reproduction | Guard |
|---|---|---|---|
| `§798` | `-O1` does not run `default<O1>`: `OptLevel::pass_pipeline_spec` (`axle_codegen/src/config.rs`) is a list of six passes (`always-inline,inline,mem2reg,sroa,early-cse,simplifycfg`) with no loop pass nor `instcombine` after inlining. The `malloc` / `free` pair of a factory called in a loop survives there, which `opt -passes='default<O1>'` removes. The spec serves as the measuring instrument for sema's guards: widening it, or replacing it, redefines what they prove. | a loop `let g = factory.at(x, y, z)` whose object does not escape, built at `-O1`: a `call @malloc` remains | an IR floor at `-O1` without `call @malloc` for this loop, re-read after each change of the spec |
| `§799` | The loads of an array's length header (`idx.len`, `mem/index/length.rs`) carry no `!tbaa`: the tagged load cannot be moved above the element writes, and the optimiser versions the loop at run time (`vector.memcheck`). Each write of the header (`new_array`, `resize`, the copy of the `realloc`) must receive the same tag, otherwise the tag is a miscompile. | a `u16[]` write loop which re-reads its length: a `vector.memcheck` block at `-O3` | an IR test without `vector.memcheck` on this loop, plus a sample that grows an array and re-reads the header |
| `§800` | Any release of a dynamic array goes through `__axle_runtime_huge_free` (`alloc/array_free.rs`, `free_dynamic_array_buffer`), because a buffer may migrate to a mapping through `__axle_runtime_buffer_realloc`. A local that is only indexed, never re-bound nor grown, does not change tier and would call `free`. To confirm first that no `new T[n]` with a non-constant count takes `HugeUnzeroed` at run time. | `new i8[n]` released at end of scope: `call @__axle_runtime_huge_free` | a test on `classify_constant_libc_buffer` for the dynamic count with `index_only`, and a sample that grows the buffer and keeps the by-type path |
| `§801` | Does the proof `unzeroed_alloc` reach `DataText.fromBytes` (`new i8[n]` filled by `raw[i] = b.get(from + i) as i8`)? The fill value is a call and a cast. Not verified. | `for (i of 0..n) raw[i] = g(i) as i8;` after `new i8[n]`: does the `calloc` keep its zero? | a test `unzeroed_alloc` on this fill |
| `§802` | A call whose result is not bound by a `let` (`f(..).m()`, an argument, a receiver) is not opened by `factory_inline`: a temporary is needed to place the object, and the evaluation order of the other operands of the instruction must be proven. | `let n = Maker::fresh(3).v;`: the call remains | a sema test where the call becomes a `StackAlloc` bound to a temporary |
| `§803` | `World.update` returns a report that `settle` discards: a factory does not open (body of nineteen instructions, object passed `mut` to three calls). A return slot provided by the caller is needed: a stamp `returns_into_slot` on the function (the only escape of the owned local: `return local`, other uses borrowed), the caller allocates in `StackAlloc` and passes the address as a hidden parameter, `return local` becomes a store. The ABI changes in the stamped `FunctionSig`. To verify: that no call in the body throws; otherwise the slot is released on the exception edge. Extends `§674`. | `let _ = world.update(..)` in a loop: one `malloc(160)` per call | an IR test without `malloc` for the result, and a balanced sample (`--alloc-stats`) |

## §804 to §817 — What the IR reading of the benches left

Surveyed on the 68 benches of `tests/bench/` at `-O0`, `-O1` and `-O3`, with the `--emit=checks` inventory of each. Each line has its reproduction and the guard that would hold it; none is fixed.

| id | Subject | Reproduction | Guard |
|---|---|---|---|
| `§804` | An element's value has no interval on read: a local array whose every write stores a bounded value (`adj[k] = seed % N`, `iters[i] = n` with `n ≤ 50`) is read back as ⊤, and the indexed access by this read keeps its bound. A summary of the contents per unaliased array is needed (union of the values stored, plus `0` if it is reset to zero). | `dijkstra_heap` `dist[v]`, `word_freq_topk`, `lru_cache`, `euler23` `reachable[sum]`, `mandelbrot` `hist[iters[idx]]`: each in the `## kept` section of its `.checks` | the entry disappears from the bench's inventory; a `range` test on an array filled with `x & 3` then read back as an index |
| `§805` | A fact of the caller does not reach the callee when it is neither a length nor a literal passed as an argument: the guard `x - n >= 0 && x + n <= 127` that precedes `boxSum` (the index is a product `(y * 129 + z) * 129 + x`, outside the affine form), the precondition `a.length >= n` of `sortInPlace`. The guards only drop after inlining at `-O3`. | `gap_dda` `boxSum` (8), `wake_hops` `sortInPlace`: each in `## kept` of its `.checks` | the entries of these functions leave `## kept`; an interprocedural test per form |
| `§806` | Arrays carried by a field have no re-read length: `self.data` of `StringBuilder` keeps a check per written digit although `_reserve(20)` guarantees the room (`text.axle` `_writeI64`), and the accesses `self.states[i]` of `strmap_intensive` post no obligation (`ObligationNeverPosed`). | `int_format` (guard per digit at `-O3`); `strmap_intensive.checks`: `0 kept` whereas the `-O1` IR keeps 4 traps | a postcondition of `_reserve` read by `relational`; the inventory also counts the copy guards (see `§816`) |
| `§807` | Relations lost by `relational`: a counter bounded by the guard of its own write (`na ≤ 26000` in `euler23`), `left ≤ right` of a sliding window, a fact carried by a `let inner : bool = y > 0 && y < H - 1` read back in a condition, a loop bound carried by the `break` exit (`voxel_dda`). | `euler23` `abundant[a]` (1e8 turns), `sliding_window_distinct` `data[left]`, `display_compose` (12 reads per pixel), `voxel_dda` `grid[...]` | each entry leaves `## kept`; a `relational` test per form |
| `§808` | `srem` remains at `-O1` on a dividend masked by `& 0x7fffffff`, which the mask makes non-negative. A sign stamp on `ArithBinary` read by `ops::arith` is needed. | `arraylist_intensive` (3 `srem` at `-O1`) | an IR test at `-O1`: `urem` in place of `srem` |
| `§809` | `-O1` does not open the small `fastcc` functions called several times in a hot loop (`trilinear`, `shBasis`, `Quat.nlerp`); their guards and the by-value call remain. Linked to `§798`. | `probe_trilinear` (8 guards per call, 6 calls per sample), `quat_slerp` | an `-O1` IR floor without `call` to these functions |
| `§810` | `unzeroed_alloc` keeps the zero of a buffer written by a conditional fill (`iters`), by the `Entry` table merged by the `HashMap` rehash (the `unzeroed` attribute lost), by `adj` / `wgt` of `dijkstra_heap`. | `mandelbrot` (51,8 MB), `hashmap_int` (rehash), `dijkstra_heap` | an `unzeroed_alloc` test per form and the `memset` / `calloc` absent from the `-O1` IR |
| `§811` | `HashSet<i64>.add` is not opened (`BodyTooLarge`, 47 instructions) in hot loops; `hashStringSeeded` is called twice per turn for the same key (`getOrDefault` then `put`), its attribute `memory(argmem: read)` preventing the CSE across the writes. | `set_jaccard` (3 M calls), `graph_bfs_hashset`, `word_freq_topk` | an IR floor with no `call` to `add` in the loop; one hash per turn |
| `§812` | `HashMap.put` clones the borrowed key before probing, and the overwrite path releases the copy at once: one allocation and one copy per `put` on a key already present. | `word_freq_topk` (2,8 M overwrites out of 3 M `put`), `hashmap_string` | `--alloc-stats`: allocations equal to insertions, not to calls |
| `§816` | The guards of the precompiled stdlib bodies do not enter `--emit=checks`: sema does not see these bodies, which arrive through the embedded bitcode, and their traps appear in the caller's IR after inlining. The guards other than `Index` in the program (copy, block copy, precheck, word access) already appear there. | `strmap_intensive`: `-O1` floor of 5 traps, inventory `0 kept, 0 other guards`; 4 traps in `main` come from `StringBuilder.appendI32`, the fifth is `_reserve$tail` | the inventory names the stdlib guards a bench reaches, and the total joins the IR floor |
| `§817` | An index proven by `relational` does not carry the exactness flags that an index covered by a precheck receives: `a[i + 1]` in `for (i of 0..n)` emits `add nuw nsw` when the loop has its precheck, and a bare `add` when the length and `n` cross the call and prove the access without a precheck. The exactness stamp reads only the coverage of the precheck. | `loop_hoist_index_operand_signs.axle` with literal counts at the call site (`shifted(a, 15)`): `%add = add i32 %loop.i.load, 1` at raw `-O1` | `index_exactness_ir` on a variant whose counts are literals |

---

## Open items consolidated from the audits

Open findings the `.claude/audit/` and `.claude/ideas/` documents carried, verified against the
code when they were moved here. Each entry names the guard that keeps it fixed.

### §884 — The ICF section partitioning is gated on Linux, while the `--icf` flag is passed on every non-macOS ELF 🟢

`--icf=safe` (and `--gc-sections`) is emitted for every non-macOS ELF target (`crates/3-codegen/axle_link/src/linker/argv.rs`), but the `.text.<name>` section partitioning that ICF and `--gc-sections` need runs only when `effective_target().is_linux()` (`crates/3-codegen/axle_codegen/src/compiler/pipeline.rs:131`). On a non-Linux ELF (FreeBSD, for instance) the user's monomorphised functions stay in one merged `.text`, so ICF folds only what the precompiled stdlib/runtime archives already put in their own sections.

Repro: build a program that instantiates one generic twice for two element types with the same body shape, cross-compile to a non-Linux ELF target, and compare the symbol count with the Linux build.

MISSING FACT: the partitioning is safe on any ELF (it touches functions, never the TLS globals; `post_link.rs` `apply_section_partitioning`), so the gate should be `is_unix() && !is_macos()` (the same set as the flag), or the flag should be restricted to Linux. Either alignment closes the gap.

**Guard**: a link-argv and partitioning test for a non-Linux ELF target, asserting that a per-function section exists whenever `--icf` is passed.
**Where**: `crates/3-codegen/axle_codegen/src/compiler/pipeline.rs` (partitioning gate, `apply_section_partitioning` call), `crates/3-codegen/axle_link/src/linker/argv.rs` (`--icf=safe`, `--gc-sections`), `crates/3-codegen/axle_codegen/src/post_link.rs`.
**Size**: S
**Source**: `.claude/audit/perf/linker/PERF_LINKER_ICF_2026-07-13.md` (S3 gate mismatch) and `.claude/audit/perf/linker/PERF_LINKER_GC_SECTIONS_2026-07-13.md` (the same gate, for `--gc-sections`).

### §885 — Read-only constants are not partitioned, so dead stdlib constants survive `--gc-sections` 🟡

`apply_section_partitioning` (`crates/3-codegen/axle_codegen/src/post_link.rs`, `apply_section_partitioning`) gives each defined function its own `.text.<name>` section but leaves every global in the aggregated `.rodata`/`.data`/`.bss`. `--gc-sections` works at section granularity, so an unreferenced constant (a lookup table, a literal of a migrated stdlib module) that shares its `.rodata` with a live constant survives. Partitioning the data by name is not done because a thread-local global (`axle_arena_cursor`, `SHF_TLS`) merged into `.data` with incompatible flags breaks the link (`post_link.rs`, the comment at the partitioning, and its test `post_link.rs` lines 209-244).

Repro: link a program that calls no function of a stdlib module with a constant table; the table is still present in `.rodata` of the executable.

MISSING FACT: partitioning only the read-only, non-thread-local globals (`is_constant()` and not TLS) into `.rodata.<name>`; `.data`, `.bss` and every TLS global stay as they are. Read-only constants never carry `SHF_TLS`, so the hazard does not reach them.

**Guard**: a `post_link` test that a non-TLS constant is placed in `.rodata.<name>` while the TLS cursor stays out of it; a link test that the unreferenced stdlib table is absent from the executable's sections.
**Where**: `crates/3-codegen/axle_codegen/src/post_link.rs` (`apply_section_partitioning`, its test module).
**Size**: M
**Source**: `.claude/audit/perf/linker/PERF_LINKER_GC_SECTIONS_2026-07-13.md` (S2 "no data-section").

### §886 — `main` keeps default visibility, so it is exported in `.dynsym` 🟢

`main` is excluded from internalisation (`post_link.rs`, `internalize_post_link`, and `is_program_entry` in `crates/3-codegen/axle_codegen_lowering/src/functions/declare.rs`), which is correct because the C runtime start-up resolves it. But nothing sets its visibility: no `set_visibility` call exists in `crates/3-codegen`, so the entry point stays in the executable's dynamic symbol table, where only the local `crt` refers to it.

Repro: `readelf --dyn-syms` on a linked executable lists `main`.

MISSING FACT: a `Hidden` visibility on the entry point (`GlobalValue::set_visibility`), which keeps it `External` for the `crt` relocation while removing the dynamic export.

**Guard**: a link test that the executable's `.dynsym` does not contain `main`, and that the object still defines it for the `crt`.
**Where**: `crates/3-codegen/axle_codegen/src/post_link.rs`, `crates/3-codegen/axle_codegen_lowering/src/functions/declare.rs` (`is_program_entry`).
**Size**: S
**Source**: `.claude/audit/perf/linker/PERF_LINKER_SYMBOL_VISIBILITY_2026-07-13.md` (S3).

### §887 — The Rust staticlibs rely on rustc's default function and data sections 🟢

The dead native kernels of `axle_runtime`/`axle_stdlib` (refcount, arena, string) are collected by `--gc-sections` only if rustc emits one section per function and per datum for these crates. Neither `.cargo/config.toml` (only the alias and the `x86_64-pc-windows-msvc` rustflags) nor the root `Cargo.toml` profiles (`lto`, `codegen-units`, `opt-level`) pin `-C function-sections=yes` or `-C data-sections=yes`. A future default change would make the dead native code uncollectable without any signal.

MISSING FACT: the flags pinned explicitly for the four staticlib builds (`.cargo/config.toml` or `RUSTFLAGS` of `crates/4-runtime/axle_runtime` and `crates/5-stdlib/axle_stdlib`), or the dependency documented in the codegen doc.

**Guard**: a watchdog (`tools/watchdogs/check_*.sh`) that fails when a staticlib build loses `function-sections`, with a fixture that omits the flag and must be rejected.
**Where**: `.cargo/config.toml`, `Cargo.toml` (profiles), `crates/4-runtime/axle_runtime/Cargo.toml` (`crate-type`).
**Size**: S
**Source**: `.claude/audit/perf/linker/PERF_LINKER_GC_SECTIONS_2026-07-13.md` (S3 native dependence).

### §888 — No observability for what `--gc-sections` removes 🟢

Nothing lets an auditor see which sections the linker drops: there is no switch that adds `-Wl,--print-gc-sections`, while the environment sentinel `AXLE_DEBUG_INFO` (`crates/3-codegen/axle_link/src/linker/flags.rs`, read by `crates/3-codegen/axle_link/src/linker.rs`) already switches link options for debugging. Without it, a size gain is measured only by diffing binary sizes.

MISSING FACT: an environment sentinel (for example `AXLE_PRINT_GC_SECTIONS`) that adds `-Wl,--print-gc-sections` to the link argv, off by default.

**Guard**: an argv unit test that the sentinel adds the flag and that the default argv is unchanged.
**Where**: `crates/3-codegen/axle_link/src/linker/flags.rs`, `crates/3-codegen/axle_link/src/linker.rs`.
**Size**: S
**Source**: `.claude/audit/perf/linker/PERF_LINKER_GC_SECTIONS_2026-07-13.md` (S4 observability).

### §891 — A `match` arm carries no branch weight, so its cold arms are laid out as likely 🟡

`match_expr` (`crates/3-codegen/axle_codegen_lowering/src/expr/match_expr.rs`) emits each arm's test as a plain `cond_br` (`cond_br(matches, on_match_bb, next_bb)`, and a second one for a guard), and the file does not import `branch_weights`. An `if` already gets `UserColdArm` from the `cold_if_arms` set that sema stamps (`crates/3-codegen/axle_codegen_lowering/src/stmt/if_stmt.rs`); no stamp reaches a `match` arm, because `cold_if_arms` is keyed on `if` statement ids. A `match` with a dominant arm and rare error arms (token dispatch, an enum with an error variant) therefore lays out each test as 50/50.

Repro: a `match tok { Number => …, Identifier => …, Error => throw … }` in a loop; `axle build --emit=llvm` shows no `!prof` on the `cond_br` of the `Error` arm.

MISSING FACT: a sema bit "this arm is cold" (an arm that throws, or calls a `cold` function on every path), keyed by the arm rather than by the `if` statement id, which codegen reads to call `attach(UserColdArm)`. As a stop-gap, a non-exhaustive guard arm is cold by construction.

**Guard**: an IR test that a `match` arm which throws carries `!prof` with the cold weight, and that a non-cold arm carries none.
**Where**: `crates/3-codegen/axle_codegen_lowering/src/expr/match_expr.rs`, `crates/3-codegen/axle_codegen_lowering/src/optimization/metadata/branch_weights.rs` (`BranchProfile::UserColdArm`), `crates/3-codegen/axle_codegen_lowering/src/stmt/if_stmt.rs` (the pattern to copy), `crates/2-sema/axle_sema` (the stamp, beside `cold_if_arms`).
**Size**: M
**Source**: `.claude/audit/perf/codegen/PERF_CODEGEN_BRANCH_WEIGHTS_2026-07-13.md` (S2).

### §892 — The refcount null-skip branch is not weighted 🟢

`emit_refcount_inc_ptr` and its decrement twin (`crates/3-codegen/axle_codegen_lowering/src/alloc/refcount/mod.rs`) emit `cond_br(is_null, cont_bb, do_bb)` for a `MaybeNull` pointer without a `NullCheck` profile; the field read (`mem/field.rs`) and the control-flow narrowing (`expr/control.rs`) already attach the same predicate with `attach_flipped(NullCheck)`. Shared pointers that are not proven non-null therefore keep an equiprobable skip branch on their hot clone and drop path.

MISSING FACT: none: the predicate and the helper exist. The change is one `attach_flipped(cg.context, br, NullCheck)` on each of the two branches.

**Guard**: an IR test that the refcount null-skip carries the `NullCheck` profile, and that a `NonNull` pointer still emits no branch.
**Where**: `crates/3-codegen/axle_codegen_lowering/src/alloc/refcount/mod.rs` (`emit_refcount_inc_ptr`, the decrement), `crates/3-codegen/axle_codegen_lowering/src/optimization/metadata/branch_weights.rs`.
**Size**: S
**Source**: `.claude/audit/perf/codegen/PERF_CODEGEN_BRANCH_WEIGHTS_2026-07-13.md` (S3 refcount).

### §893 — The `switch` of the enum drop and of the trait dispatch carries no weight (deferred) 🟢

The two `switch` instructions that LLVM receives (`stmt/drop_enum.rs` and `expr/trait_dispatch.rs`) carry no profile, and `branch_weights` has no helper for a `switch`. A default block that is almost always unreachable, or an enum whose first variant dominates, lays out the rare cases as likely. Weighting them needs a per-variant frequency that sema does not compute yet.

**Guard**: an IR test of the weighted `switch` once a frequency fact exists.
**Where**: `crates/3-codegen/axle_codegen_lowering/src/stmt/drop_enum.rs`, `crates/3-codegen/axle_codegen_lowering/src/expr/trait_dispatch.rs`, `crates/3-codegen/axle_codegen_lowering/src/optimization/metadata/branch_weights.rs`.
**Size**: M
**Source**: `.claude/audit/perf/codegen/PERF_CODEGEN_BRANCH_WEIGHTS_2026-07-13.md` (S3 switch, deferred).

### §894 — A `tail` call is not a guarantee: mutual tail recursion grows the stack on every backend level 🟠

Direct calls in tail position are marked `tail` from the sema stamp (`crates/3-codegen/axle_codegen_lowering/src/expr/calls.rs`, `set_tail_call(true)` when `effect.tail_position` is `Tail`). LLVM honours the `tail` marker only for sibling calls (same prototype and types); a call between functions of different signatures (mutual recursion `f`→`g`→`f` with distinct arities) keeps its frame at every level. `musttail` appears only in a comment in the same file ("the strict `musttail` form is left for a later pass that can verify ABI match"), and the middle-end `tailcallelim` is not in the `-O0`/`-O1` pipeline (`crates/3-codegen/axle_codegen_lowering/src/opt_level.rs`, `OptLevel::pass_pipeline_spec`).

Repro: `fn even(n : i64) : bool { if n == 0 { return true; } return odd(n - 1); }` with `odd` the mirror; at depth 10^7 the program overflows its stack under `-O0`/`-O1`, and the audit states that it passes at `-O2`, which was not re-run here (to be confirmed by running it).

MISSING FACT: a sema fact "the callee's ABI is compatible with the caller's for `musttail`" (same return and argument types and calling convention), which codegen reads to emit `musttail` (or enables `tailcallopt` on the target machine for the internal functions that are already `fastcc`).

**Guard**: a `compile_pass` sample whose mutual recursion runs at depth 10^7 at `-O0` and `-O1` (exits with the expected value, no stack overflow); an IR test that a `musttail` call is emitted for a compatible pair and that an incompatible pair is refused.
**Where**: `crates/3-codegen/axle_codegen_lowering/src/expr/calls.rs` (the `tail` marking), `crates/3-codegen/axle_codegen_lowering/src/optimization/attrs/call_conv.rs` (`fastcc`), `crates/3-codegen/axle_codegen_lowering/src/opt_level.rs` (pass spec), `crates/2-sema/axle_sema_passes/src/hir_analyses/effects/call_effects.rs` (the new fact).
**Size**: L
**Source**: `.claude/audit/perf/codegen/PERF_CODEGEN_TAILCALL_2026-07-13.md` (S2 `musttail`, S3 `tailcallelim`). Adjacent: perf §5.8 covers the HIR-side self/mutual TRE, a different mechanism.

### §895 — Indirect calls in tail position are never marked `tail` 🟢

`lower_indirect_call` (`crates/3-codegen/axle_codegen_lowering/src/expr/calls.rs`) reads the call's `CallEffect` only for the argument proofs and the post-call unwind check; the call site it builds never consults `tail_position`, whereas the direct path sets `tail`. A call through a function value or a closure in tail position therefore always keeps its frame, even when it is a sibling call LLVM could eliminate. The fact already exists on the node, so the change is pure application parity with the direct path.

MISSING FACT: none (the `tail_position` stamp exists); the change reads it on the indirect path and calls `set_tail_call(true)` on the indirect call site.

**Guard**: an IR test that a tail-position closure call carries `tail` and that a non-tail one does not.
**Where**: `crates/3-codegen/axle_codegen_lowering/src/expr/calls.rs` (`lower_indirect_call`, the direct path for comparison).
**Size**: S
**Source**: `.claude/audit/perf/codegen/PERF_CODEGEN_TAILCALL_2026-07-13.md` (S2 indirect calls).

### §930 — Inline: a purity gate on the arguments of a substituted call 🟡

The HIR inliner (`inline_trivial`) splices a callee's single return expression only when every argument is a pure arithmetic leaf. The open part is the finer gate: a read-only argument that is used once could be substituted without a temporary, which the current check refuses. The gain is sema-upstream only, because LLVM's `AlwaysInliner` already inlines the small bodies from `-O1`, so the benefit lies in making the inlined form visible to `licm`, `cse` and `peephole_cleanup`.

There is no wrong result to reproduce. The repro is a measurement: a getter-heavy loop built with `--emit=llvm` and `axle bench`, before and after the change. The change must be measured before it is kept.

**Guard**: an `inline_trivial` unit test asserting that a read-only, single-use argument is substituted, next to the existing negative half `test_inline_trivial_struct_reader_with_impure_argument_keeps_its_call`, which must stay green.

**Where**: `crates/2-sema/axle_sema_passes/src/hir_passes/dispatch/inline_trivial/mod.rs` (`try_inline_call`, the argument check); `crates/2-sema/axle_sema_passes/src/hir_analyses/dispatch/inline_decision.rs`.

**Size**: M

**Source**: `.claude/audit/perf/sema-hir/PERF_HIR_INLINE_TRE_2026-07-10.md` (finding P2-c).

### §931 — Auto-vectorisation: strided and gather accesses need a gather vector op 🟠

Loops whose accesses are strided (`samples[16 * position + lane]`) or indirect (an index array) are refused by `auto_vectorize`, because `VectorOp` has no gather, and `build_vec` has no arm for a non-unit stride. The refusal is correct; the missing piece is the operation, not the legality.

Repro: a loop reading `a[idx[i]]` (or `a[16 * i]`) and summing into an integer accumulator stays scalar under `axle build --emit=llvm`, while the same loop over `a[i]` is vectorised.

**Guard**: an IR test in `axle_cli` (or a sema test of `auto_vectorize`) asserting the gather loop vectorises once the op exists, and an `axle_sema` test asserting the index-bounds precondition is still required on the index vector.

**Where**: `crates/0-base/axle_hir_core/src/vector/op.rs` (`VectorOp`); `crates/2-sema/axle_sema_passes/src/hir_passes/loops/auto_vectorize/` (`build_vec`, `legality.rs`); the codegen lowering of `VectorOp` under `crates/3-codegen/axle_codegen_lowering/src/`.

**Size**: L

**Source**: `.claude/audit/perf/sema-hir/PERF_HIR_AUTOVEC_2026-07-10.md` (finding P3-b).

### §932 — Auto-vectorisation: widening lane-wise conversions need a conversion vector op 🟠

A map whose lanes change width (`i8` to `i32`, `f32` to `f64`) is refused by `auto_vectorize`. `VectorOp::Convert` exists as a user-facing builtin, but the auto-vectoriser never emits it, so the widening map has no vector form to be rewritten into. Refusing is correct until it does.

Repro: `for (i of 0..n) out[i] = src[i] as i32;` over an `i8` array stays scalar under `--emit=llvm`.

**Guard**: an IR test asserting the widening map vectorises once the conversion exists, and a legality test asserting the lane count follows `select_lanes` for the widened element.

**Where**: `crates/0-base/axle_hir_core/src/vector/op.rs`; `crates/2-sema/axle_sema_passes/src/hir_passes/loops/auto_vectorize/` (`build_vec`, `legality::select_lanes`); the codegen lowering under `crates/3-codegen/axle_codegen_lowering/src/`.

**Size**: L

**Source**: `.claude/audit/perf/sema-hir/PERF_HIR_AUTOVEC_2026-07-10.md` (finding P3-c).

### §933 — Array fill: the `ArrayFill` statement has no `lower_mode`, so every fill lowers the same way 🟢

`HirArrayCopyStmt` carries `lower_mode: ArrayBulkMode` (the choice between the runtime intrinsic and an inline form), but `HirArrayFillStmt` does not. Every `ArrayFill` therefore lowers through the same codegen path, and a fill cannot ask for the inline `memset` form that a small constant count would prefer.

Repro: a constant-count fill (`for (i of 0..16) buf[i] = 0;` over a byte array) emits the same call to the runtime `memset` as a runtime-count fill; no inline form is available to choose.

**Guard**: a sema test asserting `HirArrayFillStmt` carries the mode chosen by `pick_bulk_mode` as it does for `HirArrayCopyStmt`, and an IR test asserting the constant-count fill lowers inline.

**Where**: `crates/0-base/axle_hir/src/stmt/payloads/arrays.rs` (`HirArrayFillStmt`); `crates/2-sema/axle_sema_passes/src/hir_passes/idioms/array_idioms/recognise.rs` (`pick_bulk_mode`); `crates/3-codegen/axle_codegen_lowering/src/loops/bulk.rs` (the fill lowering).

**Size**: S

**Source**: `.claude/audit/perf/sema-hir/PERF_HIR_ARRAY_IDIOMS_2026-07-10.md` (finding P3-b).

### §934 — Array copy: a parameter-to-parameter copy is never `memcpy`, because the alias map does not read the `noalias` fact 🟡

`array_idioms` emits `memcpy` only on a proven non-overlap. Two array parameters are classified `Origin::Unknown` in `AliasMap`, so `provably_distinct` returns `false` and the copy stays a loop, even when both parameters carry the `noalias` fact that sema stamps on parameters (`binding.rs:126-150`). The guard is right; the read is missing.

Repro: `fn f(dst : i32[], src : i32[], n : i32) { for (i of 0..n) dst[i] = src[i]; }` keeps the element loop under `--emit=llvm`; a call site that proves distinct buffers does not change this.

**Guard**: a sema test of `array_idioms` asserting that two parameters carrying the `noalias` fact are provably distinct and yield `ArrayCopy`; the existing `ArrayCopy`-refusal test for two possibly aliased parameters must stay green.

**Where**: `crates/2-sema/axle_sema_passes/src/hir_passes/idioms/array_idioms/alias.rs` (`Origin`, `AliasMap`, `provably_distinct`); the parameter fact in `crates/0-base/axle_hir/src/program/model/bindings/binding.rs`.

**Size**: M

**Source**: `.claude/audit/perf/sema-hir/PERF_HIR_ARRAY_IDIOMS_2026-07-10.md` (finding P1-c).

### §935 — Allocation tiers: an arena allocation whose container is stack-promotable never reaches the stack 🟠

The stack collector (`EscapeCollector`) marks every value entering an aggregate as escaping, with no tracking of the container's lifetime. The arena walker (`FrameWalker`) tracks it through `held_by_alloc` and `held_by_local`. The stack pass runs before the arena pass, so an allocation owned by a stack-promotable container is placed at best in the arena. A literal merge of the two escape fixpoints was refused (NO-GO in `.claude/ideas/alloc-routing-f2-unify-design.md`); the bounded alternative keeps the two fixpoints and generalises `owned_stack` to read `held_by_alloc` read-only.

Repro: a container built in a frame and holding a `new Child(...)` that is not returned: the child stays on the arena tier, where the same child owned by a stack-promotable inlined container should be a stack slot.

**Guard**: a sema test in `escape/` asserting that an owned child of an inlined stack container is promoted to the stack, and the existing test that keeps the child of an escaping container on the heap must stay green.

**Where**: `crates/2-sema/axle_sema_passes/src/hir_passes/memory/escape/owned_stack.rs`; `crates/2-sema/axle_sema_passes/src/hir_passes/memory/escape/arena/frame_escape/walker.rs` (`held_by_alloc`, read-only); `crates/2-sema/axle_sema_passes/src/hir_passes/memory/escape/mod.rs` (the stage order).

**Size**: L

**Source**: `.claude/audit/perf/sema-hir/PERF_HIR_ALLOC_ROUTING_2026-07-10.md` (finding F2).

### §936 — Allocation tiers: `ArrayRepeat` with a non-byte-replicable fill cannot take the stack path 🟡

The stack path of an array repeat only emits a `memset`, so a fill whose value is not byte-replicable (an `i32` filled with `42`) keeps the heap tier. Sema can stamp `StackAlloca` on such a fill only once the array lowering can fill another way; the guard `byte_replicable_fill_byte` exists so that sema and codegen agree on it.

Repro: `let a = i32[16]` filled with `42` through a repeat literal stays on the heap under `axle build --alloc-stats`, while the same count filled with `0` is a stack slot.

**Guard**: a sema test asserting the non-byte-replicable repeat is routed to the stack once the lowering exists, and the existing test that refuses the stack for a non-byte-replicable value must stay green until then.

**Where**: `crates/2-sema/axle_sema_passes/src/hir_analyses/memory/alloc_routing/strategy.rs` (`byte_replicable_fill_byte`, `decide_new_array`); `crates/3-codegen/axle_codegen_lowering/src/aggregates/array/repeat.rs`.

**Size**: M

**Source**: `.claude/audit/perf/sema-hir/PERF_HIR_ALLOC_ROUTING_2026-07-10.md` (finding F6).

### §937 — Allocation tiers: the arena pass skips lambda bodies because their capture set is opaque 🟡

A lambda is an opaque value: its body lives outside the frame, so any value that may be captured must stay on the heap. Promoting an allocation captured by a lambda needs a real capture analysis of the lambda body, which does not exist today; the arena pass therefore refuses every lambda-captured allocation.

Repro: `let p = new Point(1, 2); let f = |x| p.x + x;` keeps `p` on the heap under `--alloc-stats`, although `p` never leaves the frame.

**Guard**: a sema test that promotes `p` once the capture analysis exists, and the existing test that keeps a value captured by an escaping closure on the heap must stay green.

**Where**: `crates/2-sema/axle_sema_passes/src/hir_passes/memory/escape/arena/` (the walker and its capture handling); `crates/2-sema/axle_sema_lowering/src/hir_builder/expr/ctrl/lambda.rs` (`LambdaFunction::hoist`, the lambda body).

**Size**: M

**Source**: `.claude/audit/perf/sema-hir/PERF_HIR_ALLOC_ROUTING_2026-07-10.md` (finding F8).

### §938 — Trait dispatch: a `switch` over the receiver's type tag where a per-trait vtable array would do 🟢

Trait dispatch is a `switch` on the `__type_id` word of the receiver, emitted once per `(trait, method)` in the synthesised dispatcher. The rows it switches on (`HirProgram::trait_dispatch_rows`) already carry the concrete function per `(trait, class)` and method. A constant global `[fn-ptr × M]` per `(trait, class)` would replace the comparisons; the gain is bounded (the cost grows with declarers × methods, not with call sites). The tag is a sparse 32-bit FNV hash, so a tag-indexed array has no size: the keying must be chosen first (a probe, or a vtable pointer in the object header, which is an ABI change). The plan is in `.claude/audit/proposals/codegen/trait-global-vtables.md` (commit A emits the globals unused, commit B switches the dispatcher to them).

Repro: none needed for correctness; a measurement is the first step: a method call through a trait with many declarers in a hot loop, `--emit=llvm` before and after commit B.

**Guard**: `crates/6-tools/axle_cli/tests/integration/trait_dispatch_poll_ir.rs` (the IR-text guard on this path) and the samples `tests/samples/compile_pass/generics/trait_typed_dispatch.axle` and `dyn_trait_array_dispatch.axle`, which keep their exit codes; an unknown tag and a null slot must still take the `axle_panic_msg` abort.

**Where**: `crates/3-codegen/axle_codegen_lowering/src/expr/trait_dispatch.rs`; a new `crates/3-codegen/axle_codegen_lowering/src/vtables.rs`; the rows of `crates/2-sema/axle_sema_passes/src/hir_analyses/dispatch/trait_dispatch_rows.rs`.

**Size**: M

**Source**: `.claude/audit/proposals/codegen/trait-global-vtables.md`.

### §939 — For-of over a nullable range is rejected by a shape test that peels nothing 🟢

`check_for_of_iterable` matches the iterable's type against `HirType::Range` directly, so a `Nullable<Range<T>>` iterable is refused with `for_of_non_range_iterable` (E0517), while the other checks peel `Nullable` first. The fix peels the wrapper with `HirType::peel_nullable()`, but only if the null case is proven unreachable downstream: if the range is not null-checked independently, the reject must stay. This is the lowest-priority hardening of its plan.

Repro: `let r : Range<i32>? = …; for (i of r) { … }` is refused with E0517 although the null-narrowing rules would let the body run.

**Guard**: a sema test beside `for_of_range_iterable_is_silent` (`hir_checks/types/range_check.rs`) with a `Nullable(Range(I32))` iterable asserting the chosen behaviour, and a `compile_fail` sample that keeps the reject when no narrowing proof exists.

**Where**: `crates/2-sema/axle_sema_passes/src/hir_checks/types/range_check.rs` (`check_for_of_iterable`); `crates/0-base/axle_hir_core/src/ty/wrappers/peel.rs` (`peel_nullable`).

**Size**: S

**Source**: `.claude/audit/proposals/codegen/coverage-gap-hardening.md` (item B2).

### §940 — Array element storage: a debug-only guard that the storage type agrees with the HIR mapping 🟢

`narrow_to_hir` and `widen_to_storage` special-case only `Bool` and pass every other type through, assuming the element storage type equals the natural HIR mapping. This holds today (`Char` is stored as `i32`), but a future narrowing (for example `Char` to `i16`) would corrupt array element reads and writes silently. A `debug_assert!` in the non-`Bool` branch, comparing `array_elem_storage_type(target)` with `map(target)`, turns that into a loud failure in debug builds and tests, at no cost in release.

Repro: change the storage of one element type in `array_elem_storage_type` without the HIR mapping: no test fails today, and the element reads are corrupted.

**Guard**: a debug test that makes the assertion fire for a deliberately mismatched storage type, red until the assertion is written.

**Where**: `crates/3-codegen/axle_codegen_lowering/src/types/array_storage.rs` (`narrow_to_hir`, `widen_to_storage`); `crates/3-codegen/axle_codegen_lowering/src/types/table.rs` (`array_elem_storage_type`).

**Size**: S

**Source**: `.claude/audit/proposals/codegen/coverage-gap-hardening.md` (item B3).

### §953 — Arena chunks have a fixed 64 KiB size: a scope above it makes a cascade of chunk allocations 🟡

Every arena chunk is `CHUNK_SIZE = 64 KiB`, so a scope whose live data exceeds that makes one slow-path round and one system allocation per 64 KiB, with no geometric growth. The number of allocation calls is linear in the scope's working set, where a doubling chunk size would make it logarithmic. The tail left unused at each chunk join is also abandoned (up to nearly 64 KiB), which compounds the cost. The obstacle is in the runtime: `axle_arena_mark` does not encode the active chunk's size, and `CHUNK_SIZE` is written into `*out_end` in the slow path and in `reset_to_mark`.

Repro: a loop building a request-scoped graph of about 512 KiB of small objects in an arena scope, timed under `axle bench` with the allocation counter (`--alloc-stats`): the number of chunk allocations grows with the size rather than with its logarithm.

**Guard**: the existing arena tests (`mem/arena/tests/chunks.rs`, `marks.rs`) and `test_reset_to_mark_writes_offset_end_not_address` (`mem/arena/mod.rs`) stay green; a new test that a chunk allocated after the first one has the doubled size, and that a mark taken on a large chunk resets to the right end.

**Where**: `crates/4-runtime/axle_runtime/src/mem/arena/bump.rs` (`axle_arena_alloc_slow`); `crates/4-runtime/axle_runtime/src/mem/arena/mod.rs` (`axle_arena_mark`, `reset_to_mark`); `crates/4-runtime/axle_runtime/src/mem/arena/chunk.rs`.

**Size**: M

**Source**: `.claude/audit/perf/runtime/PERF_RUNTIME_ARENA_GROWTH_2026-07-13.md` (finding S2, and the join-tail lever of S3).

### §954 — The arena freelist keeps at most 8 chunks: a loop over a larger scope re-allocates the excess every iteration 🟢

`MAX_FREELIST_CHUNKS = 8` protects against an unbounded freelist (an anti-leak choice documented in the runtime). A scope with more than 512 KiB live that is reset in a tight loop therefore returns the excess chunks to the system and re-allocates them at the next iteration. The cap could be adaptive: a high-water mark of the recent peak, with a higher absolute ceiling, so that a stable scope recycles its whole working set without pinning a one-off peak.

Repro: a loop `arena { … 700 KiB … } reset` run under `axle bench`: the chunk allocations per iteration are about the excess over 8 chunks, not zero.

**Guard**: a runtime test asserting that after a reset the freelist holds the peak of the last iteration up to the ceiling, and that a single large peak does not stay pinned beyond it.

**Where**: `crates/4-runtime/axle_runtime/src/mem/arena/chunk.rs` (`MAX_FREELIST_CHUNKS`); `crates/4-runtime/axle_runtime/src/mem/arena/mod.rs` (`axle_arena_reset`, `axle_arena_reset_to_mark`).

**Size**: S

**Source**: `.claude/audit/perf/runtime/PERF_RUNTIME_ARENA_GROWTH_2026-07-13.md` (finding S3, freelist cap).

### §956 — `synchronized` re-entrance pays the registry round trip; the lock word should live in the object 🟡

The runtime `synchronized` found by the mutex sheet (2026-07-13) takes the key's shard lock and an `Arc` clone before it tests re-entrance, so a recursive `synchronized` call pays a shared lock for a thread-local operation, and an uncontended lock costs about five or six atomics where a bare futex costs one. The sheet proposes the lock word stored in the object (a fact the sema stamps and codegen reads), or a thread-local cache of the last monitor held. The sheet's file and symbols moved; the cost has not been re-measured on the current implementation (`concurrency/synchronized.rs`, `concurrency/sync/primitives/mutex.rs`).

Repro: a recursive function whose body is `synchronized (m) { … recurse … }`, run under `axle bench` with a depth of about 10^6 calls: the time per level is the cost of the registry round trip, to be compared with an unsynchronised version.

**Guard**: a benchmark gate on the recursive case (no regression on `RawMutex`); a runtime test that re-entrance keeps its counters and evicts at the last unlock.

**Where**: `crates/4-runtime/axle_runtime/src/concurrency/synchronized.rs`; `crates/4-runtime/axle_runtime/src/concurrency/sync/primitives/mutex.rs`; the lock-word fact would be a sema stamp under `crates/2-sema/axle_sema_passes/src/hir_analyses/`.

**Size**: M (measure first; L if the lock word moves into the object)

**Source**: `.claude/audit/perf/runtime/PERF_RUNTIME_MUTEX_2026-07-13.md` (S2, S3, S4). The sheet's design is not re-verified; see its status note.

### §957 — `StringBuilder`: a float and a boolean go through throw-away strings, and there is no capacity constructor 🟡

Four costs of the Axle-written `StringBuilder` (`crates/5-stdlib/axle_stdlib/axle/text/text.axle`). `appendF64` builds a complete string with `__f64ToString` and then copies its bytes into the buffer; `appendBool` materialises `"true"` / `"false"` as strings (two allocations) to copy four or five constant bytes; the only constructor allocates 16 bytes, so a build of known size goes through every doubling (the copy cost is about twice the final size); `appendChar` calls `_reserve(1)` once per UTF-8 byte. The first and the third are the largest: a native shim that formats the float in place (`__writeF64Into`, one copy, no allocation) and a public capacity constructor fix them without changing any observable result.

Repro: `var sb = new StringBuilder(); for (i of 0..1000000) sb.appendF64(i as f64 * 0.5);` under `--alloc-stats`: about one allocation per iteration from `__f64ToString` plus the two copies; the same loop with `appendI64` allocates nothing in the builder.

**Guard**: a test on `appendF64` and `appendBool` that the allocation counter does not move during the append (the `alloc_balanced` sweep stays balanced); the existing `realloc_growth_published.axle` sample stays green after the constructor change.

**Where**: `crates/5-stdlib/axle_stdlib/axle/text/text.axle` (`appendF64`, `appendBool`, `appendChar`, `_reserve`, the constructor); `crates/4-runtime/axle_runtime/src/` and `crates/5-stdlib/axle_stdlib/native/text/text.rs` (the `__writeF64Into` shim, beside `__f64ToString`).

**Size**: S (for `appendBool`, `appendChar`, constructor); M (for the `__writeF64Into` shim)

**Source**: `.claude/audit/perf/runtime/PERF_RUNTIME_STRING_BUILDER_2026-07-13.md` (S2 and the three S3/S4 items).

### §958 — The map's growth check runs before the key probe, so an overwrite at the load threshold grows the table for nothing 🟡

`put` in `axle/collections/hashmap.axle` tests the load factor and rehashes before it probes for the key. A `put` of an existing key is an overwrite, which adds no entry, yet at the 7/8 threshold it triggers a rehash that doubles or quadruples the table (×4 below `FAST_GROWTH_LIMIT`). A workload that rewrites the same keys in a full table (counters, `map[k] = f(map[k])`) pays an O(capacity) rehash per crossing for an operation that should be an in-place store. The fix probes for the overwrite first and runs the growth check only on the real insertion path, re-probing after a rehash if one happened.

Repro: a map filled to the threshold, then a loop `m.put(k, m.getOrDefault(k, 0) + 1)` over existing keys: the capacity grows once at the threshold although `len` never changes.

**Guard**: a test that a put of an existing key at the threshold leaves `cap` and the allocation count unchanged; the existing tombstone test of the map stays green.

**Where**: `crates/5-stdlib/axle_stdlib/axle/collections/hashmap.axle` (`put`, the growth block before the probe loop).

**Size**: S

**Source**: `.claude/audit/perf/runtime/PERF_RUNTIME_HASHMAP_2026-07-13.md` (finding S2 overwrite).

### §959 — A new `HashMap` allocates three arrays at construction, even when it stays empty 🟢

The constructor of `axle/collections/hashmap.axle` allocates the metabytes, the keys and the values at once and splats the sentinels, so every empty or single-entry map (transient maps, maps of maps, a map per loop iteration) pays three `malloc` and the init loop. The usual remedy is a lazy first allocation (capacity zero, a branch on zero in the hot accessors, the first `put` performing the initial rehash), with `clear()` made consistent with that state.

Repro: `for (i of 0..1000000) { var m = new HashMap<i64,i64>(); }` under `--alloc-stats`: three allocations per iteration, none of which is ever filled.

**Guard**: a test that `new HashMap()` followed by no insertion performs no allocation, and that the first insertion performs exactly the initial one.

**Where**: `crates/5-stdlib/axle_stdlib/axle/collections/hashmap.axle` (constructor, `clear`, the accessors' zero branch).

**Size**: S

**Source**: `.claude/audit/perf/runtime/PERF_RUNTIME_HASHMAP_2026-07-13.md` (finding S3, eager construction).

### §960 — The SIMD probe loop is copied in seven methods of the map; a shared helper is blocked by a memory-ownership rule 🟢

The probe loop is written out in `put`, `__insertRaw`, `containsKey`, `get`, `getOrDefault`, `__locate` and `remove`. An improvement to the probe must be applied seven times, and a divergence is a silent bug. A helper `__probe(key) : i64` would be the form, but a method that calls a helper leaks a key buffer per call under the rule of `hir_analyses/memory/ffi_string_ownership/`, which is why the copies exist.

Repro: none; the cost is the copies themselves.

**Guard**: lift the constraint on the `ffi_string_ownership` side first; then a test that every accessor returns the same slot for the same key through the helper.

**Where**: `crates/5-stdlib/axle_stdlib/axle/collections/hashmap.axle` (the seven sites); `crates/2-sema/axle_sema_passes/src/hir_analyses/memory/ffi_string_ownership/` (the constraint).

**Size**: M

**Source**: `.claude/audit/perf/runtime/PERF_RUNTIME_HASHMAP_2026-07-13.md` (finding S4).

### §973 — Design targets without a measurement: per-task memory ceiling, carrier local queues 🟢

- **Memory ceiling**: 40 MB for 10,000 tasks is a target, not measured. Repro to measure: 10,000 `spawn`ed tasks parked on one `Semaphore`, resident memory read at steady state.
- **Scheduler**: a per-carrier local queue with work stealing and wake-to-waker placement (spec §15.2) is not found; the shipped injector queue with peer takes is in `axle_runtime/src/concurrency/distribute/injector/`.
- **Guard**: a bench under `crates/6-tools/axle_bench` with the memory figure.
- **Where**: `crates/4-runtime/axle_runtime/src/concurrency/distribute/`.
- **Size**: M.
- **Source**: `.claude/audit/proposals/concurrency/axle-concurrence-spec.md` §15.2, §18 c.

### §1108 — A bounds precheck on a `While`/`DoWhile`/`ForOf` is never discharged relationally 🟢

`note_prechecks` and `drop_discharged_prechecks` run only in the `ForLoop` arm of the relational graph builder (`bounds/relational/graph/cfg/stmt.rs`). A precheck stamped on a `while`, a `do-while` or a `for-of` is neither recorded nor removed, so a dominating relation (`n <= a.length`) cannot prove it away and the guard is paid at every entry. No miscompile: the check is simply kept.

**Repro**: a `while (i < n)` reading `a[i]` with `n <= a.length` keeps the precheck where the `for` twin drops it.
**Guard**: a pipeline test that stamps the precheck on the `while` form and asserts the relational tier removes it.
**Where**: `crates/2-sema/axle_sema_passes/src/hir_analyses/bounds/relational/graph/cfg/stmt.rs`
**Size**: S

### §1109 — The lane indices of `gather(buf, i0, …)` carry no bounds or signedness verdict, so every lane is checked 🟢

A lane index is an argument of the vector builtin, not an `Index` node, so no analysis stamps it. The lowering therefore applies the verdict of an index nothing proved to every lane: sign-extended, and compared against the buffer's count. An index the range or relational tiers can prove inside the buffer still pays its check, once per lane. No miscompile: the checks are simply kept.

The fix is a stamp, not a codegen shortcut: a per-lane verdict on the call (a serialised field, so a schema version), written by the bounds analyses that already conclude it for `a[i]`, and read by `lower_gather`.

**Repro**: `gather(table, 0, 1, 2, 3)` over a buffer of constant count 16 emits four bounds comparisons under `axle build --emit=llvm`, where `table[0]` … `table[3]` emit none.
**Guard**: an IR test next to the gather tests of `axle_cli` asserting no comparison survives for literal in-range lanes, and one asserting an unproven lane keeps its check.
**Where**: `crates/3-codegen/axle_codegen_lowering/src/vector_builtins/gather.rs` (`lower_gather`); `crates/2-sema/axle_sema_passes/src/hir_analyses/bounds/`.
**Size**: M

### §1110 — A lane of a vector masked as a whole indexes a table whose length is prechecked, and the guard stays 🟡

The scalar `x & 255` and an unsigned value (`src[i] as i64` over a `u8` buffer) are proved against a table whose length is established before the loop (`table.length >= 256`). A **lane of a masked vector** is not: `r = p & i32x8.splat(255)` then `table[r[0]]`, the mask applied to the whole vector before the lane is read, so the index is a lane read of a local, not a bare `x & c`. The refusals name `range NoRecognisedLengthAccessor` (the table is a parameter, its length is not constant) and, for the lane form, `bounds_dom` ("access is not a bare `base[index]` this walk can key on").

Consumer: an sRGB decoder, written as a vector mask followed by lane reads. The scalar-lane form `table[p[0] & 255]` is proved.

**Repro** (`axle build -O 3 --emit checks`, one entry per line in `## kept`):

```axle
fn laneMask(src : i32[], table : f32[], mut out : f32[], n : i64) : void {
    // `table.length < 256` returns above, then in a `while (i + 8 <= n)` loop:
    let r = i32x8.load(src, i) & i32x8.splat(255);
    out[i] = table[r[0]];                                    // kept: lane extraction of a masked vector
}
```

**Missing fact.** The ceiling of a lane read of a local whose only definition is `v & splat(c)` with a non-negative literal `c`: `κ0 + c`, discharged against `table.length >= c + 1` as the scalar mask is. The extraction in `affine_index` sees one expression and not the local's definition, so the fact is a stamp on the local (a single-definition vector local masked by a literal), read by the extraction.
**Guard.** An IR test asserting no `axle_panic_oob` in the raw IR for the form above, and one asserting `table.length >= 255` keeps the guard (an off-by-one must not be proved), and one with the local reassigned keeping it.
**Where**: `crates/2-sema/axle_sema_passes/src/hir_analyses/bounds/relational/graph/extract.rs` (`affine_index`).
**Size**: M
**Depends on**: `§1109` (verdict on a lane).

### §1111 — A `for (i of 0..n)` counter is not proved non-negative after an `n < 0` exit: the inventory keeps the guard, and `-O1` pays it 🟢

An access `b.p[i]` (or `o[i]` over a parameter array) in `for (i of 0..n)`, with `if (n < 0 || n > b.p.length || n > b.z.length) { return; }` above, stays in `## kept`: the upper bound is established, the **lower is not** (`relational IndexNotProvenNonNegative … upper=true lower=false`, `range OperandIntervalTooWide`: the index is read as the full `i128` interval). A counter that starts at `0` and only increases is `>= 0` by construction. Measured scope: at `-O3` LLVM recovers it (the repro below has no `axle_panic_oob` and is vectorised); at `-O1`, the default of `axle build`, the raw guards remain (9 `panic` references in the repro). So it is a cost of the default level and of the inventory's honesty, not a vectoriser blocker at `-O3`. A conjugate-gradient solver lists 4 such access guards in `## kept` (the `for` loops over `self.p`, `self.z`); binding the fields to locals and guarding with `n <= zl.length` first does **not** remove them from the inventory (tried).

**Repro**:

```axle
class Box { pub p : f64[]; pub z : f64[]; Box(n : i64) { self.p = new f64[n]; self.z = new f64[n]; } }
fn field(mut b : Box, n : i64) : void {
    if (n < 0 || n > b.p.length || n > b.z.length) { return; }
    for (i of 0..n) { b.p[i] = b.z[i] + 1.0; }   // `--emit checks`: store b.p[i] kept, "index sign unknown"
}
```

**Guard.** An IR test at `-O1`: `field` above has no `axle_panic_oob`; a variant with `for (i of -1..n)` keeps it.
**Where**: `crates/2-sema/axle_sema_passes/src/hir_analyses/bounds/relational/` (the sign source of a `ForOf` counter), `bounds/range/`.
**Size**: S
> **To reconfirm:** which of `range` or `relational` should own the sign of a `ForOf` counter, and whether the `-O3` result of `SparseCg` is as clean as the repro (the repro was read in IR; `SparseCg` only in the inventory).

### §1112 — An index `i * n + j` is proved by a precheck redone at every turn of the outer loop, not once before it 🟢

With `n * n <= m.length` established before a double loop, `m[i * n + j]` loses its per-access guard but pays a **precheck for the inner loop at each `i`** (`## kept`: `[loop 1] … precheck for (j of 0..n)`). A relation `i < n && j < n` ⇒ `i * n + j < n * n` (a bound on a product of two bounded counters) would discharge it once, before the outer loop, or not at all. The linearised dense kernels of a maths library hold the family: `Svd.decompose` (17 access guards in loops), `Gauss32.invert` (5: `a[col * n + col]`, `a[r * n + col]`), `BlockSparseSpd.factor` (47), `MinDegree.orderGraph` (27), counted in `## kept` of the committed tree without the precheck lines. The same gap as `§805` (the product `(y * 129 + z) * 129 + x` is outside the affine form) from the other side: here the length is known, the index is the product.

**Repro**: `product(m, n, s)` summing `m[i * n + j] * s` under `n * n > m.length → return`; `--emit checks` shows the inner-loop precheck, once per `i`. At `-O3` LLVM removes every trap (0 `panic` in the IR); at `-O1` 6 remain. The cost is therefore the default level's, and the `-O3` IR of the real kernels (`Svd`, `Gauss32`, `BlockSparseSpd`) has not been read.
**Guard.** An IR test: the precheck is hoisted out of the outer loop (one comparison before it); `m[i * n + j]` with `n * n > m.length` allowed keeps its guard.
**Where**: `crates/2-sema/axle_sema_passes/src/hir_analyses/bounds/` (`loop_bounds_hoist`, the affine form of `relational`).
**Size**: M
**Depends on**: `§805`, `§807`.
> **To reconfirm:** whether any of these kernels keeps a trap in its `-O3` IR (this is what would make the entry 🔴), and the share of the 86 dense-algebra guards that library reports that is this form rather than the `§805` interprocedural one, by reading the `.checks` of `SymmetricEigen::decompose` and the QR/LU pivot-column reads.

### §1114 — A field allocated with a constant count in a generic class has no known length, so a table class cannot be generic over its element 🟡

`field_len` reads "every write to this field allocates N elements" for a class field, and that fact makes `cells[k & 255]` provable without a guard. It does not apply when the class is generic over the element: `new T[256]` in `GenTab<T>` leaves `self.cells` with no recognised length (`range NoRecognisedLengthAccessor`), and the guard survives to `-O3`. The same class written for a concrete element type (`new f32[256]`) is proved, in a direct access (`t.cells[x & 255]`) and through a method (`t.at(x)`), with or without a fill loop in the constructor. A library therefore cannot ship one `Lut<T>` and has to repeat the class per element type, which is the repetition a generic exists to avoid.

Consumer: a maths library, a constant-size table for the sRGB kernels (`§1110`). It applies to tables whose size is a literal; the registry tables of a game engine, sized at run time, are another problem. The workaround in the library is one non-generic class per element type.

**Repro**: `GenTab<T>` with `constructor() { self.cells = new T[256]; }` and `at(self, k : i32) : T { return self.cells[k & 255]; }`, instantiated at `f32`: `--emit checks` keeps `read self.cells[k & 255]` and the `-O3` IR of a caller holds 4 `axle_panic_oob`; the same class with `f32` in place of `T` has none.
**Guard.** An IR test: `GenTab<f32>.at` and a direct `t.cells[k & 255]` have no `axle_panic_oob` at `-O3`; a class that allocates `new T[n]` with a variable `n` keeps its guard.
**Where**: `crates/2-sema/axle_sema_passes/src/hir_analyses/bounds/` (`field_len`, the constant-count collection per field after monomorphisation).
**Size**: S
> **To reconfirm:** whether the constant count is lost before monomorphisation (the field is analysed once, at its generic type) or after (one count per instantiation that the whole-program rule refuses to merge).

### §1115 — A function that returns an owned value cannot be entered by a switch, so a hot caller pays the switch and an opaque call at every pass 🔴

`Uncopyable::ResultNeedsRelease` refuses the copy of any function whose result owns storage. A caller such as `Cholesky.factor` (returns `Cholesky | null`) therefore stays whole and calls `Blas64.dotAt$v3` once per inner iteration: a byte load, a compare and a call the inliner cannot see through, where the build without multiversioning folded `dotAt` in. Its hot loop cannot be moved out either (`return null` leaves the function, and the wide accumulators are mutable locals read outside the loop). `hot loop move` lines in the journal now name both refusals.

**Repro**: a small bench of a Cholesky factorisation, `Cholesky.factor` at 24×24 (about ×1.7 slower than the installed 0.24.0, which has no multiversion pass), 48×48 (×1.4); equal at 100×100, faster from 200×200. A micro `dotAt` loop at n=4 is about ×1.3 slower, equal at n=15, faster from n≥200. `axle why --function dotAt` and `axle why --function factor` give the verdicts.

**Fix to study**: lift `ResultNeedsRelease` for an entry whose copy is called as `return copy(args)`, after reading `runtime/destructors.md` and the drop insertion for a returned owned value; the alternative placements (a switch at the first certain wide branch, counting wide work only when every path reaches it) are weaker.
**Guard.** `--alloc-stats` balance on a sample returning an owned value through a copy, the `alloc_balanced` sweep, and a bench row where dev is not slower than 0.24.0 at 24×24 and 48×48. The commit that brings it runs `cargo test --workspace` and `cargo test -p axle_cli --test integration` with their `--ignored` sweeps, which the journal commit did not.
**Where**: `crates/2-sema/axle_sema_passes/src/hir_passes/loops/simd_multiversion/copyable.rs` (`Uncopyable::ResultNeedsRelease`), `copy.rs` (`open_with_switches`).
**Size**: M

### §1120 — A hot loop whose body is too large to inline still has its cold hit tails inlined into it by LLVM, and the loop-carried state spills to the stack 🔴

`Tracer.traceBlocks` (the DDA walker of a voxel game) is declined for inlining (`BodyTooLarge`, 763 statements), yet LLVM inlines the cold hit tails (resolve result handling, fluid, model, texel) into it. The frame is 0x2c8 bytes, the air step runs about 80 instructions of which about 15 are stack loads and stores, and the `tm += td` chain goes through store-to-load forwarding. No stamp tells codegen which regions are cold, so nothing outlines them `noinline cold`. A branchless axis choice was tried and is 1.4 to 1.6 times slower: the branches are predictable and stay.

**Repro**: the asm of `traceBlocks` in the voxel game at `-O3` (`--emit=asm`, a debug-info build): `tmx/tmy/tmz` at `0xcc/0xd0/0x100(%rsp)`.
**Guard.** An IR test on a loop with a large cold tail: the tail is a `noinline cold` call, and the loop's phis stay in registers; the bench row of the walker.
**Where**: `crates/2-sema/axle_sema_passes/src/hir_analyses/` (a cold-region stamp beside `cold_fn`/`unpredictable_branch`), `crates/3-codegen/axle_codegen_lowering/src/optimization/` (the attribute the stamp drives).
**Size**: M
> **To reconfirm:** the 10 to 20 % of walker time attributed to the spills is an estimate.

### §1121 — A loop re-reads what does not change: an array length, a guard on a second array, a result returned through fields 🟡

In `traceBlocks`: the length of a local array not reassigned in the loop is reloaded every iteration (length loads carry only `!range`, by design in `mem/index/length.rs`); `gaps[at]` and `cache[at]` are both checked (`DominatingGuardOnAnotherArray`); `kinds[s]` keeps `NoUpperRelation`; the same gap byte is loaded twice across the back edge; `TraceHits.resolve` (not inlined) returns through five tracer-field stores and five reloads instead of values. In the DFG lookup the `at` and `at + 1` check pairs are not merged (four nodes, eight checks). In `Env.probe`, `lightAt` is called eight times, not inlined, with `curve` reloaded after each call (`lightAt` has `inlinehint nofree nounwind` and no `memory`/`nosync`; cause unknown).

**Repro**: `--emit checks` and the `-O3` IR of `traceBlocks` in the voxel game (43 `axle_panic_oob` sites).
**Guard.** IR tests: an invariant-length stamp hoists the length load; a pair of adjacent indexes is one check.
**Where**: `crates/2-sema/axle_sema_passes/src/hir_analyses/bounds/`, `crates/3-codegen/axle_codegen_lowering/src/mem/index/length.rs`.
**Size**: M
> **To reconfirm:** the cause of the missing memory attributes on `lightAt` (a guess that `axle_panic_oob` strips them was refuted by a repro).

### §1122 — A large result is copied field by field 🟡

A 12-field result is demoted to `sret`; `Hit` (17 fields) is copied 72 bytes at a time into a global and `radianceOf` holds 15 such copies.

**Repro**: an `@inline(never)` callee that returns a 12-field `struct Hit`: the IR shows the result copied field by field into its destination.
**Guard.** An IR test: the result is written through the `sret` pointer, with no intermediate copy.
**Where**: `crates/3-codegen/axle_codegen_lowering/src/` (the `sret` result path).
**Size**: M

### §1123 — `v as i32` used as a floor costs nine instructions, and an `f32` compared with an inexact literal is widened to `f64` 🟡

`let i : i32 = v as i32; if ((i as f32) > v) { return i - 1; }` lowers to `fptosi.sat`, `sitofp` and three compares (asm: `cvttss2si, ucomiss, cmovbe, ucomiss, cmovnp, cvtsi2ss, ucomiss, seta, sub`), where `roundss` (SSE4.1, present at the default baseline) plus `cvttss2si` does it; `traceBlocks` has ten such sites. `w < 0.0001` on an `f32` becomes `fpext` and an `fcmp olt double`. About 34 `fdiv` by constants (`/3`, `/15`, `/31`, `/255`) stay divisions because `FpMode::Contract` has no reciprocal licence (the reciprocal is inexact for 31, 15 and 255; replacing one in the game changed nothing measurable, so low value).

**Repro**: `cellOf(v : f32)` and `tiny(w : f32)` as above, two `@inline(never)` functions, `-O3`.
**Guard.** An IR test per shape: the floor idiom becomes `llvm.floor` or `roundss`, the `f32` compare stays in `float`.
**Where**: `crates/2-sema/axle_sema_passes/src/hir_passes/numeric/` (the floor idiom, a range stamp that drops the saturation), `crates/3-codegen/axle_codegen_lowering/src/ops/` (the literal compare).
**Size**: S

### §1124 — Scalar shading code is compiled for the baseline x86-64-v2 only, and the per-CPU copies cover vector loops alone 🟡

A voxel game built with `--target-cpu znver5` shades a pixel in 219 to 223 ns where the default build takes 240 to 276 ns, and the shaded sample goes from 445–532 to 388–458 ns a pixel; the DDA walker does not move. The shading functions (`shade`, `fogUnder`, `sky.view`) are scalar `f32` and `f64` code with `fma` and `libm` calls (`exp2` goes through the `f64` `Pure64::exp2`, 74 double operations), and no copy is selected at run time because the multiversion pass only copies functions holding a vectorisable loop.

**Repro**: the interleaved `--bench` of the game built at the default and at `--target-cpu znver5`.
**Guard.** A bench row; an IR test that a scalar function with a fusable multiply-add earns a copy under the rule of the pass and keeps its result bit for bit.
**Where**: `crates/2-sema/axle_sema_passes/src/hir_passes/loops/simd_multiversion/` (what earns a copy), `docs/internal/simd/multiversion.md`.
**Size**: L
> **To reconfirm:** the 10 to 15 % of shading the dispatch could give; the machine was loaded by another job, ±15 %.

### §1125 — With eight codegen units the dev build emits about 1.8 times the machine code of the installed compiler for the same program 🟡

A voxel game at `-O3`: the eight Axle units hold 2.96 MB of code in dev against 1.89 MB in 0.24.0 (4.5 MB against 3.0 MB on disk), and with `--codegen-units 1` the binaries are 2.82 and 2.70 MB. The growth is the split alone: dev exports fewer functions (1 047 against 1 282), which fits more bodies being defined as internal copies in every unit.

**Repro**: `axle build -O3` and `axle build -O3 --codegen-units 1` of the game with each compiler, then the section sizes.
**Guard.** A test counting the `BodyRole::Replicated` bodies of a plan against a ceiling, and the size of the bench binaries.
**Where**: `crates/3-codegen/axle_codegen_lowering/src/units.rs` (`plan`, the foldable-body rule).
**Size**: M
> **To reconfirm:** that `BodyRole::Replicated` is what grew; not counted per unit yet.

### §1126 — The cost of `simd_multiversion` on a large project is not measured 🟡

The pass probes each function of the program with a scratch rewrite to learn whether a copy would gain, then runs the body scan over all of them again after the second outlining round. A prefilter now skips a function whose body holds no float, but nothing shows what the pass costs on a project of thousands of bodies once it is in place, nor that the cost was ever the probe of bodies the program never calls: that attribution was read from the code, not profiled.

**Repro**: `axle build -O3 -v` on a voxel game, the `sema/post-check/simd_multiversion` timing line, against the same build with the pass disabled.
**Guard.** A build-time row in the bench that fails above a ratio of the pass-free build, and a test that a function the program never calls gets no probe.
**Where**: `crates/2-sema/axle_sema_passes/src/hir_passes/loops/simd_multiversion/` (`mod.rs::run`, `GainingLoops::of`, `Selection::of`).
**Size**: S
> **To reconfirm:** the attribution of the cost to the bodies the program never calls.

### §1130 — A `while (i <= n)` whose `n` the call sites bound is runtime-unrolled with a remainder: the ceiling `short_trip` proves arrives after `loop_unroll` decided 🟡

`short_trip` proves the loop runs at most eight times and now stores it as `HirLoopMeta::trip_count`, but `loop_unroll` (mandatory) runs before the interval analyses (optional) and so never reads it; the only consumers after it are the loop-continuation branch weights. The loop keeps the back end's runtime unroll with its epilogue. A hand rewrite to `for (t of 0..8) { if (i > n) { break; } … }` makes the same function vectorise and runs about twice as fast; an exit counter at the ceiling and `llvm.loop.unroll.full` were tried and did not change the code, because the back end deletes a counter it can prove redundant and reads no maximum trip count from `n`.

**Repro**: `euler34_digit_factorials`: `factorial(x % 10)` called per digit; `axle build -O 2 --emit=decisions` shows `short_trip [trip count] … applied(StaticRangeBelowLength) … at most 8 iterations`, `--emit=llvm` shows the ×8 unrolled loop with `xtraiter`.
**Guard.** An IR-floor row for `euler34_digit_factorials`, and a pipeline test that the loop's directive reads the ceiling.
**Where**: `crates/2-sema/axle_sema_passes/src/hir_analyses/loops/{short_trip,loop_unroll}`, `hir_analyses/schedule.rs`, `hir_passes/transforms_schedule/`.
**Size**: L
> **To reconfirm:** the clean route is a mandatory pass before `loop_unroll` that proves the ceiling from the intervals, which reorders `range`; or a rewrite of the counting `while` into a `for-of` with a break, which needs a fresh induction local (the `LocalId` holes landmine).

### §1135 — An `await` drops every length guard, including those over a local array no other task can reach 🟡

The relational kill rule treats any hand-off to another task as a mutation of every container (`hands_off_to_another_task` in `kill.rs`). That is right for a field or a `Shared` the other task may hold, and too wide for a local array that never escaped the frame: no other task can shrink it, yet the read after the `await` keeps its check. The cost grows with the colorless model, where any function may wait and loops that await become common.

**Repro**: `tests/bench/concurrency/idle_tasks/idle_tasks.axle`, `--emit=checks -O 1`: `parked[i]` in the loop that awaits each handle is kept; replace `await parked[i]` with a plain read of `parked[i]` and both loops are proven by `Relational`.
**Guard.** The `idle_tasks` IR-floor row drops to 0 traps, and a `kill.rs` unit test: an `await` keeps a guard whose receiver is a non-escaping local and kills one over a field.
**Where**: `crates/2-sema/axle_sema_passes/src/hir_analyses/bounds/relational/fault/fault_lower/kill.rs`; the escape fact that says a local never left the frame.
**Size**: M

### §1195 — Eight `byteAt` of a `string` in a row are eight loads and sixteen tests: a `string` has no word read 🟡

`getU64LE` and its family read a word of an array behind one span check; nothing does the same for a `string`. A word built from `byteAt(at)` to `byteAt(at + 7)` keeps, for each byte, the test `i < 0` and the test `i >= length`, each with its own exit value `-1`, so the back end never merges the eight loads into one, even right after a test that all eight bytes exist. Hashing and comparing strings by words then costs more than a loop over the bytes. A user program can only get the load by reading the address out of `&text` inside `unsafe`, which rests on the layout of `string`.

**Repro**: `fn word(s : string, at : i32) : u64 { var w : u64 = 0; for (k of 0..8) { w |= (s.byteAt(at + k) as u64) << ((k * 8) as u64); } return w; }` called under `while (i + 8 <= s.byteLength)`; `axle build -O 2 --emit=llvm` shows eight `load i8`, each behind an `or`/`select` of two compares. Measured in a server with one `memcpy` of 8 bytes instead: `String.hashCode` 0.53 to 0.136 ns per character, the hash of a short name 11.3 to 5.4 ns.
**Guard.** An IR-floor row: one `load i64` and one check for a word read of a `string`.
**Where**: `crates/5-stdlib/axle_stdlib/axle/text/text.axle` (`__stringByteAt`), `crates/4-runtime/axle_runtime/src/ffi/marshal/byte_at.rs`.
**Size**: S
> **To reconfirm:** whether the better answer is `getU64LE` accepting a `string`, or `byteAt` losing its tests under a proven range.

### §1234 — Making and dropping an array costs time in proportion to its size, a hundred times the C cost at 8 KiB 🔴

A program that makes a `u8[]`, writes one byte in it and drops it pays for every byte. The same loop in C (`clang -O2`, default runtime of the system) does not:

| Bytes | Axle | C, `malloc` + `free` | C, `calloc` + `free` |
|---|---|---|---|
| 16 | 24 ns | 15 ns | 16 ns |
| 256 | 91 ns | 15 ns | 17 ns |
| 1,024 | 197 ns | 16 ns | 20 ns |
| 4,096 | 1,060 ns | 16 ns | 34 ns |
| 8,192 | 1,873 ns | 16 ns | 46 ns |
| 65,536 | 19,544 ns | 73 ns | 421 ns |

The zeroing asked by `new` does not explain it: C with `calloc` stays at 46 ns for 8 KiB, and an Axle array filled whole, which goes through `malloc`, costs the same as one made by `calloc`. The IR of the maker holds one `calloc` and nothing else; the release goes through `__axle_runtime_huge_free`. So the time is spent under one of these two calls.

What it does to a program: copying 512 `i64` into a new array takes 850 ns, into an array kept 28 ns. Every codec, chunk or packet that returns a fresh array pays it, and the only remedy is to pass buffers around by hand.

**Repro**: `fn made(n : i64) : u8[] { let out : u8[] = new u8[n]; out[n - 1] = 1; return out; }` marked `@inline(never)`, called 4,000 times for each size and timed with `nanoTime()`.
**Missing fact.** Not established: which call spends the time. To look at first: the C runtime the program is linked with (a debug heap fills blocks on both calls), then `__axle_runtime_huge_free`.
**Guard.** A bench row: 8 KiB made and dropped under 100 ns on Windows, and the ratio between 256 B and 8 KiB under 3 below the "huge" tier.
**Size**: to be measured.
**See also** `§800` (every array release goes through the huge path), `§1241`.
> **To reconfirm:** Linux was not measured.
**Source**: requested by a server program, axle 0.25.0, Windows 11, Ryzen 9 9900X, `-O 2`, 2026-12-25. Best of nine rounds or more.

### §1235 — A loop that leaves at the first match is never vectorised: search, equality, first difference 🔴

`indexOf`, "are these two arrays equal", "is one negative", "how many bytes match" all stay scalar, one element a turn, though nothing in the body has an effect. LLVM does not vectorise these shapes from the IR it is given, and the sema rewrite takes no loop with a `return` or a `break`. These are the inner loops of maps, parsers, compressors and palettes.

| Shape, 1,024 and 4,096 `i32` | Plain loop | Written with `i32x4` | |
|---|---|---|---|
| position of a value | 0.198 ns | 0.051 ns | 3.9x |
| two arrays equal | 0.233 ns | 0.046 ns | 5.1x |

**Repro**: `for (i of 0..a.length) { if (a[i] == wanted) { return i as i32; } } return -1;`, and `for (i of 0..a.length) { if (a[i] != b[i]) { return false; } } return true;`: no vector type in the `-O 2` IR.
**Fix to study**: blocks of lanes compared, `movemask` tested once a block, and the scalar loop for the block that answers. Reading ahead is safe when the length of each array is known to cover the whole block, which the bounds analyses already prove. Equality of two whole arrays can become one `memcmp`.
**Guard.** An IR test per shape (`vector.body` or `memcmp` present), a run test with the match at every position of a block, and a loop whose body has an effect that must stay scalar.
**Where**: `crates/2-sema/axle_sema_passes/src/hir_passes/loops/auto_vectorize/`.
**Size**: L
**Source**: requested by a server program, axle 0.25.0, Windows 11, Ryzen 9 9900X, `-O 2`, 2026-12-25. Best of nine rounds or more.

### §1236 — A method loop that reads `self.w` and stores through `self.out[i]` stays scalar: five times slower than with two locals 🔴

```axle
for (i of 0..self.w) { self.sums[i] = self.cells[i] * 3 + self.w; }     // 0.250 ns an element, scalar
let w = self.w; let from = self.cells;
for (i of 0..w) { self.sums[i] = from[i] * 3 + w; }                      // 0.050 ns an element, vectorised
```

The store of an `i32` element may, for LLVM, overwrite the `i32` field `w` and the array field, so both are read again at each turn and the loop cannot be widened. No Axle program can make an element of a `new i32[]` overlap a field of an object. The natural way to write a method is the slow one, and the hot loops of three large programs bind their fields by hand for this reason.

**Missing fact.** The same as `§322` (an element leaf disjoint from the field leaf), measured there on one `len` load and called invisible: here it decides whether the loop is vectorised at all, hence 🔴. Hoisting the fields in sema, when the body holds no call and no store to that field, would do as well.
**Repro**: the two loops above as methods of a class with `w : i32`, `cells : i32[]`, `sums : i32[]`, marked `@inline(never)`.
**Guard.** An IR test: the first form contains `vector.body` and no load of `w` in the loop; a body that writes `self.w` keeps its reads.
**Where**: see `§322`; `crates/2-sema/axle_sema_passes/src/hir_passes/loops/licm/`.
**Size**: M
**Depends on**: `§322`; `§308` is the same family through a raw pointer.
**Source**: requested by a server program, axle 0.25.0, Windows 11, Ryzen 9 9900X, `-O 2`, 2026-12-25. Best of nine rounds or more.

### §1237 — A `string` does not remember its hash: a map lookup reads the whole key again each time 🟠

`HashMap<string, V>.getOrDefault` on a map of eight entries, same key objects at every turn:

| Key | Time |
|---|---|
| `i32` | 1.7 ns |
| `string` of 5 letters | 7.5 to 8.3 ns |
| `string` of 66 letters | 14.2 to 14.6 ns |

The time grows with the length: the key is hashed, then compared, over all its bytes, even when the object looked for is the one stored. The JVM keeps the hash in the string and compares the references first. The difference was measured on the search of a tag by its name: 6.2 ns against 1.3 ns.

**Fix to study**: (1) compare the addresses before the bytes; (2) a hash word in the header of heap strings, filled at the first use; (3) for a literal key, the hash worked out at compile time. The seed of the map (`§1031`) must be mixed in after the kept hash, and the kept hash must itself resist chosen keys: a weak one would let a client fill one bucket.
**Repro**: two maps with the keys `name0`..`name7` and a 66-letter prefix followed by the number, 1,024 lookups a round.
**Guard.** A bench row: a lookup with a 66-letter key kept by the caller costs less than 1.3 times one with a 5-letter key.
**Where**: `crates/5-stdlib/axle_stdlib/axle/collections/hashmap.axle`, the string header in `crates/4-runtime/axle_runtime/src/`.
**Size**: L
**See also** `§811` (the hash called twice in a turn).
**Source**: requested by a server program, axle 0.25.0, Windows 11, Ryzen 9 9900X, `-O 2`, 2026-12-25. Best of nine rounds or more.

### §1238 — Two stores side by side, `out[2 * i]` and `out[2 * i + 1]`, are not vectorised: ten times slower than an interleaving shuffle 🟠

Splitting bytes into nibbles takes 0.252 ns a byte with the plain loop and 0.024 ns with two `shuffle` on `u8x16`. Same shape: grey to RGBA, mono to stereo, UTF-8 to UTF-16, complex numbers. LLVM has the transformation (interleaved access groups), but one bounds test stays in the loop even though `out.length < a.length * 2` returned above it, and a loop with a trap is not widened.

**Repro**: `if (out.length < a.length * 2) { return; } for (i of 0..a.length) { out[i * 2] = a[i] & 15; out[i * 2 + 1] = a[i] >> 4; }` over `u8[]`: one `axle_panic_oob` and no vector type at `-O 2`.
**Missing fact.** `i < n` and `2 * n <= out.length` give `2 * i + 1 < out.length`: a scaled index against a scaled length.
**Guard.** An IR test: no trap and a `vector.body`; with `out.length < a.length * 2 - 1` the test stays.
**Where**: `crates/2-sema/axle_sema_passes/src/hir_analyses/bounds/relational/`.
**Size**: M
**See also** `§931` (strided and gather accesses), `§1112` (`i * n + j`).
> **To reconfirm:** that LLVM widens the loop once the trap is gone.
**Source**: requested by a server program, axle 0.25.0, Windows 11, Ryzen 9 9900X, `-O 2`, 2026-12-25. Best of nine rounds or more.

### §1239 — A division by a number that does not change in the loop is done in full at every turn 🟡

A constant divisor becomes a multiplication; a divisor read before the loop does not. `out[i] = a[i] / d` over `i32` takes 1.07 ns an element and stays scalar, since the baseline has no vector division. With the reciprocal worked out once before the loop it takes 0.44 ns, 2.4x. Grids, palettes, buckets, tables and tick intervals all divide by a size read from a field.

**Fix to study**: the magic number and shift of the divisor worked out once in the preheader (the algorithm is in `axle_common`, used for constants, and in `strength_reduce.rs`), then a high multiply in the body, with the zero and `-1` tests hoisted. Only when the loop runs enough turns to repay it.
**Repro**: `for (i of 0..n) { out[i] = a[i] / d; }`, `d` a parameter: `sdiv` in the body at `-O 2`. The 0.44 ns were measured with a product by an `f64` reciprocal, right only for the values of the bench: it gives the order of the gain, not the fix.
**Guard.** An IR test: no `sdiv` in the loop; a run test over every sign, `d` = 1, -1, the least integer, and the abort on 0.
**Size**: L
**Depends on**: `§1039` (high multiply) for 64-bit divisors.
**Source**: requested by a server program, axle 0.25.0, Windows 11, Ryzen 9 9900X, `-O 2`, 2026-12-25. Best of nine rounds or more.

### §1240 — A graph of objects dropped together is released one block at a time 🟠

An object holding 256 `Shared` leaves, each with one array of 8 `i64`, costs 42 ns a leaf to make and drop, and the drop runs on the thread that lets go of the root. Loading 14,324 such objects in a server takes 76 to 80 ms on eight workers, and 122 to 130 ms once they are freed: freeing costs more than half as much as loading.

**Fix to study**: (1) a region a value owns, so that a tree whose parts never leave it is dropped as a whole (`§6.1` widens this for frames only, not for a tree that is returned); (2) handing a large drop to an idle worker, when no destructor has an effect; (3) inline storage of an owned array of fixed length, which removes one block per leaf.
**Repro**: `class Leaf { pub data : i64[]; }`, `class Tree { pub parts : Shared<Leaf>[]; }`, 1,000 trees of 256 leaves.
**Guard.** A bench row for the tree, and the balance of `--alloc-stats`.
**Size**: XL
**See also** `§6.1`, `§672`, `§1234` (part of the 42 ns is the cost of the blocks themselves).
**Source**: requested by a server program, axle 0.25.0, Windows 11, Ryzen 9 9900X, `-O 2`, 2026-12-25. Best of nine rounds or more.

### §1241 — An array filled whole by a copy loop is zeroed first 🟡

`let out : i64[] = new i64[n]; for (i of 0..n) { out[i] = v + i; }` allocates with `malloc`: the analysis sees that every cell is written. Put `out[i] = a[i]` in the body, with `n = a.length`, and the loop becomes one `llvm.memcpy` over the whole block, but the allocation stays a `calloc`: the block is written twice. It is the most common way to fill a new array.

**Cost** 🟡: in C, `calloc` over `malloc` is 30 ns at 8 KiB and 350 ns at 64 KiB. In Axle it is hidden today behind `§1234`.
**Missing fact.** `unzeroed_alloc` reads the element stores and not the copy the idiom pass has made of them.
**Guard.** An IR test: `malloc` for the copy of `n` cells into an array of `n`; `calloc` when the copy is shorter.
**Where**: the `unzeroed_alloc` analysis and the array copy idiom of `axle_sema_passes`.
**Size**: S
**See also** `§801`, `§810`: other fills the same proof misses.
**Source**: requested by a server program, axle 0.25.0, Windows 11, Ryzen 9 9900X, `-O 2`, 2026-12-25. Best of nine rounds or more.

### §1242 — The position of the least element, and a copy in reverse order, are left to scalar code 🟢

Two short loops every program holds. Over 4,096 `i32`:

| Shape | Plain loop | By hand | |
|---|---|---|---|
| position of the least element | 0.125 ns | 0.078 ns (the least first, then its position) | 1.6x |
| `out[i] = a[n - 1 - i]` | 0.093 ns | 0.049 ns (`shuffle([3, 2, 1, 0])`) | 1.9x |

The least value alone is vectorised; adding `at = i` beside it is what stops the loop.

**Repro**: `if (a[i] < low) { low = a[i]; at = i as i32; }`, and the reversed copy after `if (out.length < n) { return; }`: no vector type in the `-O 2` IR of either.
**Guard.** An IR test per shape; for the position, a run test with equal least values (the first must win).
**Where**: `crates/2-sema/axle_sema_passes/src/hir_passes/loops/auto_vectorize/`.
**Size**: M
**Source**: requested by a server program, axle 0.25.0, Windows 11, Ryzen 9 9900X, `-O 2`, 2026-12-25. Best of nine rounds or more.

### §1247 — Splitting into codegen units makes LLVM do several times the work: a server never finishes at the default 🔴

Whole build at `-O 2`, 24 logical cores. « Default » is no `--codegen-units`.

| Program | 0.25.0 installed, default | 0.25.0-dev `bc9f595`, default | the same, `--codegen-units 1` |
|---|---|---|---|
| a server | 22 s | stopped at 100 s, not finished | **36 s** (LLVM 20.8 s) |
| one test program | 12.2 s | 26.9 s (LLVM 22.1 s) | **8.9 s** (LLVM 4.5 s) |

With `591dfe8` the server was stopped at 900 s, and the test program took 77 s by default against 17 s in one unit, 57 s in four. `bc9f595` holds « a unit is a stretch of the program », which helps and does not settle it.

**It is not the program that grew**: the raw IR of the test program goes from 108,887 to 114,211 instructions (+5 %) between the two compilers. The builds ran beside others, so read the ratios, not the seconds.

**Likely cause, not proven**: every unit folds its own copy of each library and replicated body it reaches, and optimises it again (`§1125` measures the same thing in machine code).

**Direction**: the default stays at one unit when the copies outweigh the split; a body is optimised once and the other units see only its declaration, or a copy small enough to inline.
**Workaround**: `--codegen-units 1`.
**Guard**: a bench of build time on a program of several packages: the default is never slower than one unit.
**Where**: `crates/3-codegen/axle_codegen_lowering/src/units.rs`.
**Size**: M
**See also** `§1125`, `§625`.
**Source**: requested by a server program, Windows 11, Ryzen 9 9900X, 2026-12-25.

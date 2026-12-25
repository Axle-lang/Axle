# Ledger — the open work, by theme

This folder **is** the ledger. The monolithic file that bore that name has been split into seven subjects: its 2 500 lines tangled everything together, and nobody reads a 2 500-line file to find out what remains on exceptions. What is here is only the index — the entries live in the seven files below.

## The seven files

| File | What goes in it |
|---|---|
| [`bugs.md`](bugs.md) | what crashes, corrupts memory or miscompiles |
| [`features.md`](features.md) | new language / stdlib capabilities |
| [`perf.md`](perf.md) | throughput — healthy by omission today |
| [`refactor.md`](refactor.md) | debt with unchanged behaviour, no observable surface |
| [`tooling.md`](tooling.md) | compiler tooling, LSP, CLI, infrastructure tests, benchmarks |
| [`docs.md`](docs.md) | internal documentation debt |
| [`reference.md`](reference.md) | not work: invariants, tripwires, conventions, checklists |

Alongside, two catalogues that are not task lists:
[`optimisations.md`](optimisations.md) (the catalogue by **missing fact**: what the compiler could establish and does not, with the prerequisite that blocks each) and [`lsp-roadmap.md`](lsp-roadmap.md) (the LSP scope).

Each thematic file opens with an index table (id, title, severity or cost, area) and groups its entries by category; each entry carries the lines **Where** (verified paths), **Docs** (the `docs/internal` page to read first), **What blocks**, **Guard** and, depending on the file, **Repro**, **Size**, **Severity** or **Cost**, and **Depends on**. A line `> **To reconfirm:**` marks what no reading of the code has yet confirmed.

A workstream in progress has its own file: [`cleanup.md`](cleanup.md) — the simplification of the core crates (`axle_hir`, the sema crates `axle_sema`, `axle_sema_lowering`, `axle_sema_passes`, `axle_sema_core` and `axle_sema_kernel`, and the back-end crates `axle_codegen`, `axle_codegen_lowering`, `axle_codegen_kernel` and `axle_codegen_llvm_kernel`), with the findings, their batch and their proof.

The WebAssembly workstream has its own: [`wasm.md`](wasm.md) — what is needed for a wasm target to exist (pointers, back-end, runtime, limited mode), with what is verified and what is not. Its umbrella entry is `§334`.

The runtime conversion to Axle has its own: [`runtime-conversion.md`](runtime-conversion.md) — a file-by-file inventory of what could be written in Axle, what each batch requires of the language, and what must stay in Rust.

Object sharing has its own: [`object-sharing.md`](object-sharing.md) — a design for counting a class held by more than one owning place, so `self.b[0] = self.a[0]` copies the reference and is safe by construction. It closes `§370`.

Colorless concurrency has its own: [`colorless-concurrency.md`](colorless-concurrency.md) — removing `async fn`: the compiler infers which functions suspend, and `spawn` runs a task as a state machine, on the carrier's stack, or with a stack of its own. Its umbrella entry is `§1137`.

A workstream spec lives here for as long as it is being coded, and **leaves with it**. What survives of it is what remains open, folded into the thematic file that concerns it — a resolved fact does not stay in the ledger, otherwise the only way to know what remains is to reread everything.

## How to read a `§N.M`

The numbers are **stable identifiers**: they do not follow the order of the document, are not renumbered, and **do not change** when an entry moves from one file to another. That is what lets one ledger entry cite another — `§5.11.5` refers to the same subject whatever the filing — and lets the table below remain the only thing that moves.

A `§N.M` is cited **in this folder, and nowhere else**: not in a code comment, not in a test, not in a sample. The file moves, the entry disappears when the work is done, and the code, for its part, outlives both — the invariant goes in the comment in its own words, the reference goes in the commit message (CONV-031).

The table below says where each id lives today. It is the only place to update when an entry moves.

| id | Subject | File |
|---|---|---|
| `§0.0` | `SlotDropKind::of_value` returns `None` for an array: a discarded result leaks | [`bugs.md`](bugs.md) |
| `§862` | An array field whose value enters once into a struct literal never again releases what a store moves | [`bugs.md`](bugs.md) |
| `§841` | A value stored afterwards in a field that a struct literal carries sometimes remains unreleased | [`bugs.md`](bugs.md) |
| `§842` | The payload of an enum field of a struct is never released | [`bugs.md`](bugs.md) |
| `§843` | The environment of a closure passed directly as an argument is never released at `-O 0` | [`bugs.md`](bugs.md) |
| `§772` | An accessor that returns a field of its receiver leaks the receiver at `-O 0` | [`bugs.md`](bugs.md) |
| `§775` | Four silent or unproven refusals in `drop_insertion`: leak or unproven read | [`bugs.md`](bugs.md) |
| `§824` | Leaks that the reread of `main..fix/ledger-sweep` probed | [`bugs.md`](bugs.md) |
| `§829` | Suspicions from the branch's second reread, to probe | [`bugs.md`](bugs.md) |
| `§0.2` | — Session remainder (resumption order) | [`reference.md`](reference.md) |
| `§0.05` | Deferred adoptions and residues of the front-end campaigns | [`refactor.md`](refactor.md) |
| `§716` | Storage decision-makers still outside the centre (remainder of batch D) | [`refactor.md`](refactor.md) |
| `§753` | The cleanup from the diff review of `fix/ledger-sweep` is not finished | [`refactor.md`](refactor.md) |
| `§792` | What the review of `hir_checks`, `codegen`, `lint` and `cli/tests` left | [`refactor.md`](refactor.md) |
| `§798` | What the HIR/IR reading of a voxel game left: `-O1`, header TBAA, `huge_free`, `unzeroed_alloc`, unlinked calls, return slot (`§798`–`§803`) | [`perf.md`](perf.md) |
| `§804` | What the IR reading of the benches left: array contents, caller facts, fields, relations, sign of divisions, `-O1` inlining, zeros, collections, atomic bound, guards outside `Index`, exactness of an index proven without precheck (`§804`–`§817`) | [`perf.md`](perf.md) |
| `§0.06` | Latent assumptions, healthy today | [`reference.md`](reference.md) |
| `§0.07` | Narrowing casts — what the proof does not reach yet | [`features.md`](features.md) |
| `§1` | Context & ground rules | [`reference.md`](reference.md) |
| `§3.1` | Why it matters | [`features.md`](features.md) |
| `§3.2` | What blocks pure-Axle collections (LANGUAGE features) | [`features.md`](features.md) |
| `§3.3` | Migration state — what is pure Axle, what stays native | [`features.md`](features.md) |
| `§3.4` | Mid-term enabler: `axle_runtime::syscall` layer | [`features.md`](features.md) |
| `§3.5` | Long-term enabler: lambdas | [`features.md`](features.md) |
| `§3.7` | Pure-Axle (regular/heap) stdlib classes | [`features.md`](features.md) |
| `§4.1` | Handles in a user class: tag or generation first | [`features.md`](features.md) |
| `§5.6` | Match exhaustiveness beyond `bool` | [`features.md`](features.md) |
| `§5.7` | Loose-numeric `Return` / `CallArgument` (design discussion) | [`features.md`](features.md) |
| `§5.13` | Socket streams are handles, and need not be | [`features.md`](features.md) |
| `§5.8` | Scalar-optimisation transform follow-ups | [`perf.md`](perf.md) |
| `§5.9` | Async — remaining ergonomic & cooperative work | [`features.md`](features.md) |
| `§5.10` | Field reclaim still flow-insensitive | [`features.md`](features.md) |
| `§5.11` | Trait / generics surface — residual edges | [`features.md`](features.md) |
| `§5.12` | Overload resolution — no ambiguity detection | [`features.md`](features.md) |
| `§6.0` | LLVM metadata — the levers blocked on the engine side | [`perf.md`](perf.md) |
| `§6.1` | Arena tier — widen the promotion of the owned graph (Phase 3) | [`perf.md`](perf.md) |
| `§6.2` | Sema → HIR enrichment (move decisions out of codegen) | [`perf.md`](perf.md) |
| `§6.3` | LLVM metadata polish (sprint-01 LLVM_EMISSION_GAPS) | [`perf.md`](perf.md) |
| `§6.4` | Codegen perf (open) | [`perf.md`](perf.md) |
| `§6.5` | Codegen emission shape | [`perf.md`](perf.md) |
| `§6.8` | Build time is the LLVM back-end, and the back-end is the bounds-checks | [`perf.md`](perf.md) |
| `§6.9` | The floor of a binary: what remains after weaning | [`perf.md`](perf.md) |
| `§6.10` | The density of a class hierarchy is left on the table | [`perf.md`](perf.md) |
| `§6.11` | Cross-language LTO: inlining the allocation cache | [`perf.md`](perf.md) |
| `§6.12` | LLVM-EH stricte (re-open when inkwell exposes funclets) | [`features.md`](features.md) |
| `§6.6` | Other open codegen items | [`refactor.md`](refactor.md) |
| `§6.7` | Deferred-with-rationale (each has a doc-comment at source) | [`refactor.md`](refactor.md) |
| `§6.1b` | Arena tier — residual debt | [`perf.md`](perf.md) |
| `§7` | LSP Phase 5 | [`tooling.md`](tooling.md) |
| `§7.1` | Editor distributions | [`tooling.md`](tooling.md) |
| `§8` | SIMD — follow-ups | [`features.md`](features.md) |
| `§9` | CLI / tooling | [`tooling.md`](tooling.md) |
| `§10` | Maintenance refactors | [`refactor.md`](refactor.md) |
| `§10.1` | Oversize files (> 450 LoC) — split needed | [`refactor.md`](refactor.md) |
| `§10.2` | Folder re-clustering proposed | [`refactor.md`](refactor.md) |
| `§10.4` | Visibility refactor | [`refactor.md`](refactor.md) |
| `§10.5` | Pipeline build vs CLI duplication | [`refactor.md`](refactor.md) |
| `§10.6` | DRY helpers (sprint-01 P3 items) | [`refactor.md`](refactor.md) |
| `§10.7` | Naming + visibility opportunistic cleanups | [`refactor.md`](refactor.md) |
| `§10.8` | Runtime — memory SSOT | [`refactor.md`](refactor.md) |
| `§11.1` | Consolidated conventions (reminder) | [`reference.md`](reference.md) |
| `§11.2` | Stdlib modules outstanding | [`features.md`](features.md) |
| `§11.3` | Open API decisions | [`reference.md`](reference.md) |
| `§12` | Resumption checklist | [`reference.md`](reference.md) |
| `§13` | Invariants to preserve | [`reference.md`](reference.md) |
| `§14` | Tripwires | [`reference.md`](reference.md) |
| `§15.1` | Exception capture `!` postfix + `Result<T, E>` / `Option<T>` | [`features.md`](features.md) |
| `§15.2` | Incremental build / function-level cache | [`tooling.md`](tooling.md) |
| `§15.3` | Fuzzing infrastructure (libFuzzer + sanitizers matrix) | [`tooling.md`](tooling.md) |
| `§15.4` | Async follow-ups — reactor, scheduler, lifted gates | [`features.md`](features.md) |
| `§15.5` | Syntax coherence sweep — remainder | [`features.md`](features.md) |
| `§15.6` | Stdlib Rust→Axle migration — detailed plan | [`features.md`](features.md) |
| `§15.7` | LSP handler taxonomy (optional) | [`refactor.md`](refactor.md) |
| `§15.8` | Sema↔codegen contract P0 violations | [`refactor.md`](refactor.md) |
| `§15.9` | Perf opportunities catalogue (sprint-02 PERF_AUDIT) | [`perf.md`](perf.md) |
| `§16.2` | Property-based tests (proptest) | [`tooling.md`](tooling.md) |
| `§16.3` | Snapshot tests (insta) for LSP / diag / IR | [`tooling.md`](tooling.md) |
| `§16.5` | Watchdog fixture coverage | [`tooling.md`](tooling.md) |
| `§16.6` | Residue of the responsibility campaign | [`tooling.md`](tooling.md) |
| `§17` | Documentation debt | [`docs.md`](docs.md) |
| `§18.2` | The named comparable suite | [`tooling.md`](tooling.md) |
| `§18.4` | Dashboard remainders | [`tooling.md`](tooling.md) |
| `§18.5` | Long tail | [`tooling.md`](tooling.md) |
| `§19` | Multi-crate / workspaces — follow-ups | [`features.md`](features.md) |
| `§20` | Unsigned integers — missing stdlib surface | [`features.md`](features.md) |
| `§21.8` | `T \| null` on a value type owning a resource | [`features.md`](features.md) |
| `§22.2` | `bincode` unmaintained — `stdlib_meta.bin` to migrate (wincode / postcard / rkyv) | [`tooling.md`](tooling.md) |
| `§22.4` | Two HIR→CFG descents outside `cfg::descent`, held back by two distinct obstacles | [`refactor.md`](refactor.md) |
| `§24` | No CLI spelling to switch a feature off | [`features.md`](features.md) |
| `§23.1` | Residual runner volumes — the VPS disk fills up (runner side) | [`tooling.md`](tooling.md) |
| `§25` | A Windows host cannot link for Linux — the driver probe ignores PATHEXT, the link line has neither `--target` nor `--sysroot` | [`tooling.md`](tooling.md) |
| `§26` | R9 does not see what a `use` binds across a seam | [`tooling.md`](tooling.md) |
| `§27` | Field privacy stops at the stdlib threshold | [`features.md`](features.md) |
| `§28` | A struct literal initialises a field the site does not see | [`features.md`](features.md) |
| `§31` | `int_eval` folds a shared fact under a policy | [`refactor.md`](refactor.md) |
| `§32` | `HirProgram` carries side tables | [`refactor.md`](refactor.md) |
| `§35` | A program-wide derivation is redone up to nine times | [`refactor.md`](refactor.md) |
| `§38` | A `static` field is a constant, not yet mutable storage | [`features.md`](features.md) |
| `§42` | The two sides of the allocation counter do not cover the same paths | [`tooling.md`](tooling.md) |
| `§492` | No profile MCP tool: an agent reads a terminal report | [`tooling.md`](tooling.md) |
| `§493` | What the instrumented tree does not see | [`tooling.md`](tooling.md) |
| `§494` | `axle profile --sample`: Windows ignores `--frequency` and `--timeout`, the other platforms have nothing | [`tooling.md`](tooling.md) |
| `§496` | Auditing a program's memory and CPU: plan written, nothing built | [`tooling.md`](tooling.md) |
| `§497` | No runtime `assert`, and the only hard-abort primitive is an `extern "C"` of the `ffi/` module | [`features.md`](features.md) |
| `§499` | No breaking-change policy, and nothing measures what breaking changes break | [`features.md`](features.md) |
| `§507` | An aggregate has only one owner: no implicit copy, `own` to transfer, `share` to share | [`features.md`](features.md) |
| `§508` | Three optimisations depend on the whole program, so they change without the line changing | [`features.md`](features.md) |
| `§509` | A getter that returns an owned field leaks the whole object, without a diagnostic | [`features.md`](features.md) |
| `§510` | Low-level control stops at `extern "C"` | [`features.md`](features.md) |
| `§511` | Concurrency exposes two entry points for a thread, and a `join` that throws on the happy path | [`features.md`](features.md) |
| `§512` | The same intent has several call forms in the stdlib | [`features.md`](features.md) |
| `§513` | `type X = Y` creates a distinct type, not an alias | [`features.md`](features.md) |
| `§514` | Language rules the docs do not write down | [`docs.md`](docs.md) |
| `§515` | A value type cannot be shared: `share a` on a struct is the intended door, and it is refused | [`bugs.md`](bugs.md) |
| `§501` | Corpus sweeps redo the same compilations | [`tooling.md`](tooling.md) |
| `§57` | On a unix without `futex`, waiting on the synchronisation primitives is a nap | [`tooling.md`](tooling.md) |
| `§70` | `ptr<T>` is not a first-class type: neither auto-dereference nor `p + n` | [`features.md`](features.md) |
| `§71` | No block carries a value, so `unsafe` is not an expression | [`features.md`](features.md) |
| `§72` | A call to `extern "C"` is not an unsafe operation | [`features.md`](features.md) |
| `§73` | No compile-time assertion (`static_assert`) | [`features.md`](features.md) |
| `§74` | No `axle test`: a user test is an example with an exit code | [`tooling.md`](tooling.md) |
| `§75` | The warnings family is declared and never emitted | [`tooling.md`](tooling.md) |
| `§77` | No operator overloading | [`features.md`](features.md) |
| `§78` | A payload enum cannot carry another one | [`features.md`](features.md) |
| `§79` | No directory visibility or port | [`features.md`](features.md) |
| `§80` | An LLVM type is minted at the lowering site, not requested from the mapper | [`refactor.md`](refactor.md) |
| `§81` | Collections that own a class element: the reclaim machinery closes in one block | [`refactor.md`](refactor.md) |
| `§83` | A trait-typed field carries no property | [`features.md`](features.md) |
| `§84` | Enum modernisation: what still blocks | [`features.md`](features.md) |
| `§86` | `axle_mutex_destroy` has no producer | [`features.md`](features.md) |
| `§88` | Cross-platform codegen: the tests are thin | [`tooling.md`](tooling.md) |
| `§94` | A foreign symbol linked twice, on both sides of a boundary | [`tooling.md`](tooling.md) |
| `§95` | No measurement of heap drift over time | [`perf.md`](perf.md) |
| `§108` | A handle whose index comes out as `i64` keeps its register slot | [`bugs.md`](bugs.md) |
| `§112` | A `match` pattern covers neither a tuple nor a float literal | [`features.md`](features.md) |
| `§117` | A FIFO's open or close and a destructor's flush hold the carrier | [`features.md`](features.md) |
| `§119` | A `Shared<T>` that crosses no thread still pays the shared path | [`perf.md`](perf.md) |
| `§121` | Some sites wait for a child outside the watchdog, so a sample that does not return still freezes the suite | [`tooling.md`](tooling.md) |
| `§125` | `Console::print*` pays a round trip per call, and the numeric half pays none | [`perf.md`](perf.md) |
| `§127` | The program entry: the design is settled, nothing is built | [`features.md`](features.md) |
| `§130` | A `Thread` that is never joined keeps its register slot for ever | [`features.md`](features.md) |
| `§139` | The offload pool caps out: beyond that, the blocking spellings queue on it | [`features.md`](features.md) |
| `§145` | The injector is a single `Mutex<VecDeque>`, taken by every frame `spawn` | [`perf.md`](perf.md) |
| `§146` | The end of a coroutine offload job wakes every carrier parked on its condvar | [`perf.md`](perf.md) |
| `§148` | A distributed `spawn` followed by an `await` costs ~44× the same local round trip | [`perf.md`](perf.md) |
| `§149` | The carrier that boots runs none of the tasks it launches | [`perf.md`](perf.md) |
| `§165` | A task handle is a bare `i64` throughout the runtime | [`refactor.md`](refactor.md) |
| `§168` | Since the carrier reservation, a burst-launched team of tasks slumps again | [`perf.md`](perf.md) |
| `§174` | Four `Thread` results stay leaking by choice (tuple, alias, trait slot, `async fn`) | [`bugs.md`](bugs.md) |
| `§179` | The end of an offload job does not wake a carrier parked on its event queue | [`perf.md`](perf.md) |
| `§180` | A task deadline is not removed when the task resumes before it | [`perf.md`](perf.md) |
| `§181` | A `close()` broadcasts the abandon to every thread that has an event loop | [`perf.md`](perf.md) |
| `§182` | A blocking `ServerSocket.accept()` holds an offload worker and wakes every 50 ms | [`perf.md`](perf.md) |
| `§183` | A blocking-mode read or write on a socket always takes a worker, a `Vec` and a copy | [`perf.md`](perf.md) |
| `§184` | A bounded name resolution costs a worker, a detached thread and a channel | [`perf.md`](perf.md) |
| `§185` | A task that allocates nothing in the arena still mints its `ArenaSlot` | [`perf.md`](perf.md) |
| `§186` | The trait dispatch rows are re-derived by every caller of `TraitRows::of` | [`perf.md`](perf.md) |
| `§187` | The carrier pool size ignores a cgroup's CPU quota | [`perf.md`](perf.md) |
| `§188` | `io_abandon` keeps a socket → keys index beside the reactor's | [`refactor.md`](refactor.md) |
| `§189` | The export rule for waits is written once per build script | [`refactor.md`](refactor.md) |
| `§190` | The carrier pool sizing policy lives in `host/cpu_count.rs` | [`refactor.md`](refactor.md) |
| `§191` | Runtime symbol names written out in plain text in invariant messages | [`refactor.md`](refactor.md) |
| `§192` | `axle_coro_is_done` does not say the question it asks | [`refactor.md`](refactor.md) |
| `§193` | Nothing refuses an image that enables shadow stacks (CET) | [`tooling.md`](tooling.md) |
| `§194` | No end-to-end test sees the `probe-stack` of a `spawn` or `join` thunk | [`tooling.md`](tooling.md) |
| `§199` | A blocking-mode stream read or write wakes its worker every `POLL_SLICE_MILLIS` at rest | [`perf.md`](perf.md) |
| `§200` | The runtime's module graph is only checked in pairs: its long cycles are seen by nothing | [`refactor.md`](refactor.md) |
| `§201` | Root runtime modules live in a folder that has its own `mod.rs` | [`refactor.md`](refactor.md) |
| `§203` | `fact-write-outside-setter` only knows the setters of `HirLocal` / `HirParameter` / `HirFunction` | [`tooling.md`](tooling.md) |
| `§204` | A cross build folds the stdlib and the host runtime into the target module | [`tooling.md`](tooling.md) |
| `§208` | The injector looks for a carrier's oldest task by scanning the queue | [`perf.md`](perf.md) |
| `§209` | The "ten largest files" table in `sema/tree.md` is kept by hand and is not regenerated | [`tooling.md`](tooling.md) |
| `§210` | The MCP server can answer from a binary older than the tree, without refusing | [`tooling.md`](tooling.md) |
| `§212` | The invariant engine has no "a field ≤ a constant" form | [`perf.md`](perf.md) |
| `§213` | The difference kernel cannot state a product invariant | [`perf.md`](perf.md) |
| `§217` | Five refcount guard branches per iteration, and why LLVM keeps them | [`perf.md`](perf.md) |
| `§228` | HIR traversal discipline: walk hole, `matches!` audit, descent parity | [`refactor.md`](refactor.md) |
| `§229` | `for_lsp()` is an exclusion list, and a comment outlived its function | [`refactor.md`](refactor.md) |
| `§230` | The `for … of` loop does not express what `while` still covers | [`features.md`](features.md) |
| `§232` | Unified annotation engine (`axle_attr`) — design not built, never taken up | [`features.md`](features.md) |
| `§234` | A family of analyses exposed to agents: `axle` subcommand or MCP tool? | [`tooling.md`](tooling.md) |
| `§241` | The reserved traits of `collections.axle` describe a contract no shipped container honours | [`refactor.md`](refactor.md) |
| `§251` | No loop labels | [`features.md`](features.md) |
| `§252` | A reserved word is reserved everywhere, and the diagnostic does not say so | [`features.md`](features.md) |
| `§253` | No default parameters | [`features.md`](features.md) |
| `§254` | No automatic module discovery | [`features.md`](features.md) |
| `§257` | An exception wrap loses the cause, and nothing converts on propagation | [`features.md`](features.md) |
| `§263` | Failure must travel in the value flow, rather than in a per-thread state | [`features.md`](features.md) |
| `§267` | Three walks of the `catch` frames, three coverage relations | [`refactor.md`](refactor.md) |
| `§268` | `HirCallTarget::Constructor` has no producer any more, and resolution by name sees only the first constructor | [`refactor.md`](refactor.md) |
| `§269` | Nothing says that a function runs only once | [`perf.md`](perf.md) |
| `§271` | Atomic reference counts in code that never leaves the thread | [`perf.md`](perf.md) |
| `§272` | A pointer base that comes from an `i64` loses provenance, and its accesses are `align 1` | [`perf.md`](perf.md) |
| `§273` | `dijkstra_heap` reads its heap through an access that stays silent out of bounds | [`tooling.md`](tooling.md) |
| `§362` | Two samples "parked then returned" leak at `-O1` | [`tooling.md`](tooling.md) |
| `§535` | A value stored behind a trait, or a conversion box to a trait, is not released | [`bugs.md`](bugs.md) |
| `§536` | The exception path leaves an allocation unreleased | [`bugs.md`](bugs.md) |
| `§537` | The HTTP client leaves buffers unreleased | [`bugs.md`](bugs.md) |
| `§538` | A task, a launch or its result value is not released | [`bugs.md`](bugs.md) |
| `§539` | A string or an element shared with a container is not released | [`bugs.md`](bugs.md) |
| `§696` | A local moved into an `own` parameter on one branch is not released on the other path | [`bugs.md`](bugs.md) |
| `§542` | Two codes without a `compile_fail` sample, and two diagnostics that say something other than the rule | [`tooling.md`](tooling.md) |
| `§543` | An editor launched at the `-O0` floor would find the transformations that `for_lsp` drops | [`tooling.md`](tooling.md) |
| `§878` | Semantic highlighting: `defaultLibrary` without an origin fact, neither operators, nor `full/delta`, nor keywords when the analysis fails | [`tooling.md`](tooling.md) |
| `§544` | `axle toolchain install` has never been run end to end | [`tooling.md`](tooling.md) |
| `§545` | No artifact shows the IR of the path pruned by `reach` | [`tooling.md`](tooling.md) |
| `§280` | An abandoned task handle leaks on copy by assignment and in a partially drained `Future<T>[]` | [`bugs.md`](bugs.md) |
| `§281` | A reserved word is reserved everywhere, with no grammatical context | [`bugs.md`](bugs.md) |
| `§287` | `ctor_field_init::super_required` re-derives two facts from `ctor_check` | [`refactor.md`](refactor.md) |
| `§288` | A `return` always goes through `lower_into_slot`, and only `bounded_reads` peels the `NullableWrap` | [`refactor.md`](refactor.md) |
| `§289` | The uniqueness of a C symbol (E0778) is checked per crate, while the doc says "per program" | [`refactor.md`](refactor.md) |
| `§292` | No constant associated with a type | [`features.md`](features.md) |
| `§293` | `mut` on a parameter carries two meanings | [`features.md`](features.md) |
| `§297` | `drop()` names the destructor with Rust's word for "release" | [`features.md`](features.md) |
| `§298` | `@upsert`: five public roles for an idiom probe | [`features.md`](features.md) |
| `§299` | The naming of stdlib modules: stutter and catch-all | [`features.md`](features.md) |
| `§300` | `Thread` absent from the prelude | [`features.md`](features.md) |
| `§301` | The "close to the bug" error families require a declaration | [`features.md`](features.md) |
| `§302` | Surface ergonomics: the proposals from the second review | [`features.md`](features.md) |
| `§483` | A `match` pattern refuses a value `struct` while the class works | [`features.md`](features.md) |
| `§484` | Memory surface: what remains after `share` / `unshare` / `new T[n]` | [`features.md`](features.md) |
| `§486` | A cycle of strong `Shared<T>` references is not detected | [`features.md`](features.md) |
| `§488` | A task that parks while holding a lock is seen by no one | [`features.md`](features.md) |
| `§485` | Range types, numeric analysis and multidimensional iteration | [`features.md`](features.md) |
| `§304` | At `-O1`, the inliner duplicates the live bounds and nothing folds them | [`perf.md`](perf.md) |
| `§305` | A host thread the runtime did not create becomes carrier 0 if it launches the first task, and dies with what others parked on it | [`tooling.md`](tooling.md) |
| `§306` | `floorDiv` keeps an `sdiv` followed by its sign correction where an `ashr` suffices | [`perf.md`](perf.md) |
| `§307` | Auditing the `.ll` of voxel and of the benchmarks: the method, its scripts and its pitfalls | [`tooling.md`](tooling.md) |
| `§308` | A `self` field read through a raw pointer is reloaded on every iteration | [`perf.md`](perf.md) |
| `§309` | An exit to `axle_panic_*` is enough to exclude a loop from the vectoriser (the stable-callee verdict is shipped; what remains are the callees that loop or go through a trait) | [`perf.md`](perf.md) |
| `§310` | `default<O3>` is not at a fixed point: a second pass still folds guards (the vectoriser tail is shipped) | [`perf.md`](perf.md) |
| `§312` | `floorToInt() as i32` pays a saturating 64-bit conversion followed by a truncation | [`perf.md`](perf.md) |
| `§315` | Indexing an `i32` by an `i64` costs `shl 32` / `ashr` before the `gep` | [`perf.md`](perf.md) |
| `§316` | Aggregates passed by value multiply the `extractvalue` and the SLP noise | [`perf.md`](perf.md) |
| `§317` | IR noise that nobody reads: `fadd contract 0.0`, `assume` at `-O3`, `vectorize.enable=false` at `-O1` | [`perf.md`](perf.md) |
| `§319` | `main` releases just before `__axle_exit(0)` | [`perf.md`](perf.md) |
| `§322` | TBAA: an array element and a field of the same type share a leaf | [`perf.md`](perf.md) |
| `§323` | The default `-O1` level leaves 1,1× to 2,7× on numeric code | [`perf.md`](perf.md) |
| `§324` | `f64x8.fma` becomes eight libm `fma` calls at the baseline target | [`perf.md`](perf.md) |
| `§325` | `StringBuilder._reserve` grows by an explicit copy, and what a `realloc` would recover is unmeasured | [`perf.md`](perf.md) |
| `§328` | A class that has a base always pays the pre-constructor `memset`: a `throw` allocates through `calloc` | [`perf.md`](perf.md) |
| `§330` | No multiversioning of auto-vectorised loops (v2 baseline against a modern CPU) | [`perf.md`](perf.md) |
| `§332` | Phase order: the perf drain, perf, cleanup, then CLI functions | [`tooling.md`](tooling.md) |
| `§333` | No debugger: neither DWARF (`-g`) nor a DAP adapter | [`tooling.md`](tooling.md) |
| `§334` | No web playground, and no WebAssembly target | [`tooling.md`](tooling.md) |
| `§335` | The docs are neither embedded in the compiler, nor versioned, nor served as `.md` to agents | [`tooling.md`](tooling.md) |
| `§336` | A Windows host must install the system linker by hand (CRT, SDK) | [`tooling.md`](tooling.md) |
| `§337` | Changelogs are not published on the site | [`tooling.md`](tooling.md) |
| `§338` | Language surface announced (macros, annotations, inline IR, JSON, intervals) without a ledger entry | [`tooling.md`](tooling.md) |
| `§340` | Two generic classes that name themselves through their parameter are refused | [`bugs.md`](bugs.md) |
| `§344` | The receiver leaks when the result is a projection of itself | [`bugs.md`](bugs.md) |
| `§345` | Generic supertrait edges have no type arguments, and a contract slot naming a generic class is not bound | [`bugs.md`](bugs.md) |
| `§351` | A nested occurrence of a generic instance is rewritten into a name then read back from the crate's name table: the round trip through a string is the fragility | [`bugs.md`](bugs.md) |
| `§354` | A trait default of a dependency whose body names something other than `self`, its parameters and their members is refused | [`bugs.md`](bugs.md) |
| `§356` | `huge_calloc` forcibly populates a mapping that `calloc` would leave lazy | [`perf.md`](perf.md) |
| `§358` | A frame buffer weighs on the stack of a recursive function | [`perf.md`](perf.md) |
| `§359` | The growth of `ArrayList` clones the guard of its copy in every inlined call | [`perf.md`](perf.md) |
| `§360` | The bounds of `main` in `dijkstra_heap` survive `-O3` | [`perf.md`](perf.md) |
| `§368` | An applied or generic trait keeps its `switch` per site | [`perf.md`](perf.md) |
| `§466` | A pool of reused cells leaks its moved cells: the resetting of a grid grows without end | [`bugs.md`](bugs.md) |
| `§524` | `mut` is accepted on a scalar or enum parameter, where it changes nothing | [`bugs.md`](bugs.md) |
| `§526` | Reassigning a `mut` parameter does not have the same effect for a class and for a struct | [`bugs.md`](bugs.md) |
| `§527` | A `for … of` variable or a `try` resource cannot be written | [`bugs.md`](bugs.md) |
| `§528` | Class invariants are checked by re-resolving each method on every pass | [`perf.md`](perf.md) |
| `§530` | Ownership facts are rebuilt by every pass that reads them | [`perf.md`](perf.md) |
| `§640` | An image stencil keeps a trap per load when the index is not the counter | [`perf.md`](perf.md) |
| `§546` | `x as i32` on a bounded float remains an `fptosi.sat` | [`perf.md`](perf.md) |
| `§547` | A by-value struct helper is not inlined into the per-pixel loop | [`perf.md`](perf.md) |
| `§548` | No scalar reinterpretation between float and integer | [`features.md`](features.md) |
| `§549` | Manual SIMD: the float lanes have neither square root nor indexed read | [`features.md`](features.md) |
| `§550` | No profile of a real program without administrator rights | [`tooling.md`](tooling.md) |
| `§552` | `hash_key`, `cmp3` and `sort_key` dispatch on the type in codegen | [`refactor.md`](refactor.md) |
| `§553` | Two codegen readers keep in production a fallback that only the test fixtures reach | [`refactor.md`](refactor.md) |
| `§555` | Eighteen `mod.rs` carry logic, and four inline test modules remain to be extracted | [`refactor.md`](refactor.md) |
| `§556` | Monomorphisation recovers the class and the method of a symbol by splitting it, and synthesised names are written inline | [`refactor.md`](refactor.md) |
| `§557` | The HIR abbreviates the names of the AST, and its nodes carry thirty-three `bool` flags | [`refactor.md`](refactor.md) |
| `§558` | `fuse_entries` rewrites the accesses through a hand-rolled walk with a `_ =>` arm | [`refactor.md`](refactor.md) |
| `§559` | The store of an address into an integer field of an async frame is reconciled from the LLVM shape | [`refactor.md`](refactor.md) |
| `§561` | An AST `Statement` weighs 384 bytes and an `ExpressionKind` 112: every node pays for its largest variant | [`perf.md`](perf.md) |
| `§562` | Each codegen unit adds some thirty MB to the peak of a build | [`perf.md`](perf.md) |
| `§563` | The conditionals that sema passes produce have arms of different widths, reconciled at emission | [`refactor.md`](refactor.md) |
| `§564` | Diagnostics still display `&T` and `arena<T>`, and the completion `[T; n]` | [`refactor.md`](refactor.md) |
| `§565` | A local alias of a `Shared<T>` field keeps its atomic inc/dec pair on every pass, whereas `self` holds the object | [`perf.md`](perf.md) |
| `§566` | The array length load stays in the loop behind the first guard | [`perf.md`](perf.md) |
| `§567` | The `--emit decisions` log names neither the function nor the line of a verdict | [`tooling.md`](tooling.md) |
| `§568` | At `-O0`, the bounds guards that sema has proven are emitted anyway | [`perf.md`](perf.md) |
| `§569` | An index masked or affine in two counters keeps its guard up to `-O3` | [`perf.md`](perf.md) |
| `§570` | `x.sqrt()` on an `f32` goes through a stdlib function, on an `f64` through the intrinsic | [`perf.md`](perf.md) |
| `§571` | A float proven positive does not yield a positive index once converted | [`perf.md`](perf.md) |
| `§574` | A "vectorised" transcendental falls back to scalar libm calls: no vector maths library | [`perf.md`](perf.md) |
| `§575` | Single-instruction operations have no name in the language: `fma`, `copysign`, `clamp`, rotations, bit counting | [`perf.md`](perf.md) |
| `§577` | `@float(fast)` does not enable reciprocal estimates: `x / sqrt(y)` remains a root and a division | [`perf.md`](perf.md) |
| `§578` | `cbrt` is a scalar libm call that blocks the vectorisation of its loop | [`perf.md`](perf.md) |
| `§643` | An index `base + i` whose `base` does not move is taken for a scattered access | [`perf.md`](perf.md) |
| `§644` | Almost all functions carry `inlinehint`: the IR doubles at `-O2` as a fallback | [`perf.md`](perf.md) |
| `§646` | Some ten checks each do their own walk of the whole program | [`perf.md`](perf.md) |
| `§647` | Three hand-written walks beside a shared door | [`perf.md`](perf.md) |
| `§580` | A native function that fills a buffer is held to `mut` only by its declaration | [`bugs.md`](bugs.md) |
| `§641` | A checked `throw` of a local bound from a call is reported twice | [`bugs.md`](bugs.md) |
| `§582` | `==` compares the contents: exact mixed numbers, tuples and `T[N]` remain to do | [`features.md`](features.md) |
| `§583` | `Path` cannot list a folder | [`features.md`](features.md) |
| `§585` | The runtime refuses any 32-bit pointer: choose `wasm64` or `wasm32` | [`wasm.md`](wasm.md) |
| `§586` | No wasm back-end: neither a target axis, nor LLVM, nor a linker | [`wasm.md`](wasm.md) |
| `§587` | The runtime assumes an OS: allocator, console, clock, output | [`wasm.md`](wasm.md) |
| `§588` | Nothing refuses `spawn`, networking or TLS in limited mode, with a named diagnostic | [`wasm.md`](wasm.md) |
| `§589` | `async fn` has no single-threaded event loop | [`wasm.md`](wasm.md) |
| `§590` | The embedded stdlib and the inlined native leaves are built for the host only | [`wasm.md`](wasm.md) |
| `§591` | The pure logic of the runtime could be written in Axle, to reduce the OS seam | [`wasm.md`](wasm.md) |
| `§592` | Axle has no mutable global state | [`runtime-conversion.md`](runtime-conversion.md) |
| `§593` | Axle has no thread-local variable | [`runtime-conversion.md`](runtime-conversion.md) |
| `§594` | Axle's atomics cover only the stdlib cells | [`runtime-conversion.md`](runtime-conversion.md) |
| `§595` | No "no-allocation" mode for Axle code that underpins the allocator | [`runtime-conversion.md`](runtime-conversion.md) |
| `§596` | No import of a host function outside libc (`memory.grow`, `fd_write`) | [`runtime-conversion.md`](runtime-conversion.md) |
| `§597` | A layout shared between Axle and the runtime has no single source for its structs | [`runtime-conversion.md`](runtime-conversion.md) |
| `§598` | The proof harness of a conversion is not written | [`runtime-conversion.md`](runtime-conversion.md) |
| `§599` | The string and division leaves: six files, replace the `rustc → .ll` workaround | [`runtime-conversion.md`](runtime-conversion.md) |
| `§600` | Pure functions: `hash`, `stackfmt`, diagnostic formatting | [`runtime-conversion.md`](runtime-conversion.md) |
| `§601` | The filesystem (`fs_shims`) in Axle FFI, one port per OS | [`runtime-conversion.md`](runtime-conversion.md) |
| `§602` | Arguments, environment, time, sleep, console output in Axle FFI | [`runtime-conversion.md`](runtime-conversion.md) |
| `§603` | The SIMD kernels (`fma`, `reduce`, `vmath`) on Axle's `vec<T,N>` | [`runtime-conversion.md`](runtime-conversion.md) |
| `§604` | Exceptions: registry, release, stash | [`runtime-conversion.md`](runtime-conversion.md) |
| `§605` | Tiered allocation: arena, recyclers, `Shared` refcount | [`runtime-conversion.md`](runtime-conversion.md) |
| `§606` | The heap: "huge" tier and global allocator | [`runtime-conversion.md`](runtime-conversion.md) |
| `§607` | The task scheduler (waiting, channels, table, carriers) | [`runtime-conversion.md`](runtime-conversion.md) |
| `§608` | What must stay in Rust: assembly, signals, `futex`, threads | [`runtime-conversion.md`](runtime-conversion.md) |
| `§609` | What is cut rather than converted | [`runtime-conversion.md`](runtime-conversion.md) |
| `§610` | The I/O reactor in Axle: one port per OS, symbols unchanged | [`runtime-conversion.md`](runtime-conversion.md) |
| `§757` | The archives shipped without `std`: `no_std` on the stable toolchain, Windows parity | [`runtime-conversion.md`](runtime-conversion.md) |
| `§611` | `copy` duplicates neither a function value, nor a `Weak<T>`, nor a nullable struct | [`features.md`](features.md) |
| `§470` | A `get(i) ?? d` access on a collection keeps its bound since `size()` became `i64` | [`perf.md`](perf.md) |
| `§392` | A spawn with a boxed result pays an exception poll even when the target is proven non-throwing (catalogue 3.5) | [`optimisations.md`](optimisations.md) |
| `§393` | The catch chain builds an `icmp eq`/`or` cascade in O(subclasses) per clause (catalogue 3.6) | [`optimisations.md`](optimisations.md) |
| `§394` | An array-value receiver spreads into an entry alloca per access site (catalogue 5.9) | [`optimisations.md`](optimisations.md) |
| `§395` | `ArrayList.removeAt` reallocates the whole buffer on every removal | [`perf.md`](perf.md) |
| `§396` | `indexOf` / `lastIndexOf` are naive O(n·m) scans, and `charAt(i)` is O(n) | [`perf.md`](perf.md) |
| `§397` | Two independent derivations of "who can throw" | [`refactor.md`](refactor.md) |
| `§398` | `InstantiationKey::of` = `format!("{args:?}")`: a cache key by Debug format | [`refactor.md`](refactor.md) |
| `§399` | The ownership lattice walker is a tree, not a CFG | [`refactor.md`](refactor.md) |
| `§400` | The memory correctness of the collections lives in sema, with no safety net in their crate | [`refactor.md`](refactor.md) |
| `§414` | TLS: all failures indistinguishable, negative timeout unspecified | [`bugs.md`](bugs.md) |
| `§417` | `#[axle_native]`: no panic safety net → exception ahead of the C ABI | [`bugs.md`](bugs.md) |
| `§418` | The native scan of `build.rs` checks only the name and the arity: neither the parameter types, nor the order, nor the return type | [`tooling.md`](tooling.md) |
| `§433` | Generic instantiation loses the unwind snapshots: the owned locals of the frame leak on the throwing path of stdlib generics | [`bugs.md`](bugs.md) |
| `§435` | A thread prepared by `Thread::create` and never launched leaks its argument block | [`bugs.md`](bugs.md) |
| `§449` | `loop_bounds_hoist` is declared `StampPass` "never adds" but rewrites `check` and retargets `call.target` | [`refactor.md`](refactor.md) |
| `§450` | Three missing `requires` edges in the schedule: the order depends on the declaration, not on the contract | [`refactor.md`](refactor.md) |
| `§452` | `set_declared_array_uninit_ok`: two writers of the same fact in two phases with no edge between them | [`refactor.md`](refactor.md) |
| `§453` | `returns_fresh_alloc`: three writers in three phases, one of them an eraser, with no declared edge | [`refactor.md`](refactor.md) |
| `§454` | The handover reads the `returns_owned_string` proof before it is complete | [`refactor.md`](refactor.md) |
| `§455` | `EnumeratedCalls` declares the complete constructors that no walk lists | [`refactor.md`](refactor.md) |
| `§456` | `sole_class_bodies`: a missing dispatch row counts as agreement on the single body | [`refactor.md`](refactor.md) |
| `§617` | The teardown of an enum payload classifies its array elements in codegen | [`refactor.md`](refactor.md) |
| `§619` | The entry identity and the promotion of `main`'s return are recomputed by codegen | [`refactor.md`](refactor.md) |
| `§620` | The `udiv`/`sdiv` choice and the `INT_MIN / -1` clause are derived from the ranges by codegen | [`refactor.md`](refactor.md) |
| `§621` | The atomicity of a reference count without a `Refcount*` node is recomputed by codegen | [`refactor.md`](refactor.md) |
| `§622` | Widths, extensions and `nsw`/`nuw` claims are composed at emission | [`refactor.md`](refactor.md) |
| `§623` | Codegen again decides the allocation strategy, the constructor, the release and the layout of an environment | [`refactor.md`](refactor.md) |
| `§624` | Codegen derives the shape of a GEP, a `catch` clause, an enum tag and a length from the shape of a type or a value | [`refactor.md`](refactor.md) |
| `§625` | The split into codegen units derives from the shape of the program what sema knows | [`refactor.md`](refactor.md) |
| `§626` | The LLVM kernel decides policies that its caller should decide, and names the language | [`refactor.md`](refactor.md) |
| `§627` | `validate_references` looks at no call target and no expression `LocalId` | [`refactor.md`](refactor.md) |
| `§628` | The fingerprint of the program does not read the content of strings and allocates a `String` per table entry | [`refactor.md`](refactor.md) |
| `§629` | The `inbounds` proof is tied to the index, not to the allocation | [`refactor.md`](refactor.md) |
| `§631` | `store_word` does not know the width of the word, and `ByteSwap` does not carry its own | [`refactor.md`](refactor.md) |
| `§632` | The strategy of a comparison is chosen by codegen from the shape of the types and of the lowered value | [`refactor.md`](refactor.md) |
| `§633` | The class hierarchy and the archive lookup are each derived twice | [`refactor.md`](refactor.md) |
| `§634` | The files of `axle_codegen` and of its kernel that the wave of tests did not cover | [`tooling.md`](tooling.md) |
| `§771` | The network test of the closed port fails when another test takes the port | [`tooling.md`](tooling.md) |
| `§825` | One hundred and seventy-eight internal rustdoc links do not resolve, and no gate sees it | [`tooling.md`](tooling.md) |
| `§635` | The teardown of a `T[N]` of structs emits one instruction per slot, with no ceiling | [`refactor.md`](refactor.md) |
| `§780` | The two occurrence walks of `elements/` each carry their own line table | [`refactor.md`](refactor.md) |
| `§818` | The fixpoint of `purity` is written by hand, and its output at the ceiling is silent | [`refactor.md`](refactor.md) |
| `§819` | The rule "a shift is taken modulo the width" is derived twice | [`refactor.md`](refactor.md) |
| `§820` | `ExitFrames` holds three parallel stacks that nothing binds | [`refactor.md`](refactor.md) |
| `§821` | `ScopeStack::iter` sorts each frame on every call | [`refactor.md`](refactor.md) |
| `§822` | `Graph::of` silently drops an edge whose endpoint is not numbered | [`refactor.md`](refactor.md) |
| `§823` | Two forward solvers in the kernel: `solve_forward` and `forward_dataflow_widened` | [`refactor.md`](refactor.md) |
| `§844` | The escape analysis reads the inside of `drop_insertion`, a pass that runs after it | [`refactor.md`](refactor.md) |
| `§845` | The escape analysis and `drop_insertion` rule out the coroutine frame on two conditions | [`refactor.md`](refactor.md) |
| `§846` | Facts of `drop_insertion` computed at two windows of the pipeline | [`refactor.md`](refactor.md) |
| `§857` | The IR floor of the benchmarks at O2 is held only on Windows | [`tooling.md`](tooling.md) |
| `§638` | The vector kernels `sinf` / `cosf` are proposed without looking at the target architecture | [`refactor.md`](refactor.md) |
| `§639` | `copy` of a string silently shares the source when the clone builtin is missing | [`refactor.md`](refactor.md) |
| `§648` | The lowering choice for a call lives in the order of an `if let` chain in codegen | [`refactor.md`](refactor.md) |
| `§649` | Shape decisions are still taken by codegen from a type or a value | [`refactor.md`](refactor.md) |
| `§650` | The null-guarded release is written four times in codegen | [`refactor.md`](refactor.md) |
| `§651` | Small repetitions noted on the branch reread | [`refactor.md`](refactor.md) |
| `§652` | The `Walker` of `drop_insertion` copies the program's tables and redoes reads per function | [`refactor.md`](refactor.md) |
| `§653` | Repetitions and names noted in `drop_insertion`, `relational` and the codegen of runtime calls | [`refactor.md`](refactor.md) |
| `§654` | Recognisers copied and gates to open in `axle_hir`, noted in the passes and the analyses | [`refactor.md`](refactor.md) |
| `§655` | Findings from the reread of the sema kernel, of `axle_sema_facts` and of the checks | [`refactor.md`](refactor.md) |
| `§656` | Findings from the reread of the comments in `drop_insertion`, the HIR constructor and `peephole` | [`refactor.md`](refactor.md) |
| `§657` | Comments flagged as doubtful by the unification pass, unverified | [`docs.md`](docs.md) |
| `§668` | The arena: safety basis, closure hole, doc drifts | [`perf.md`](perf.md) |
| `§669` | An argument lent to a call disqualifies the arena loop and the frame array | [`perf.md`](perf.md) |
| `§671` | An arena array whose elements are released has no finalizer | [`perf.md`](perf.md) |
| `§672` | The owned child of an arena container built by a (non-inlined) call is forced onto the heap | [`perf.md`](perf.md) |
| `§674` | A small object returned then released by the caller goes through the heap | [`perf.md`](perf.md) |
| `§457` | The sema→codegen fact table (pass 4 GLM, 2026-11-01) | [`reference.md`](reference.md) |
| `§471` | The formatter rebuilds comments, blank lines and extents from the bytes: the AST does not carry them | [`tooling.md`](tooling.md) |
| `§472` | The findings of the review RFC-AXLE-2026-11 (language surface) | [`features.md`](features.md) |
| `§848` | A `catch` clause already covered by an earlier clause is accepted and never runs | [`bugs.md`](bugs.md) |
| `§849` | `use … as Alias` is ignored when the imported name is a type | [`bugs.md`](bugs.md) |
| `§850` | A function bearing the name of an imported symbol produces a "compiler bug" message | [`bugs.md`](bugs.md) |
| `§852` | Assigning a non-null value does not make the variable non-null | [`features.md`](features.md) |
| `§853` | A parameter of type `void` is accepted | [`bugs.md`](bugs.md) |
| `§854` | A static field or an enum variant reached through `.` gives "Undefined variable" instead of E0027 | [`bugs.md`](bugs.md) |
| `§855` | E0004 carries two meanings: writing an immutable, reaching a member that is not visible | [`bugs.md`](bugs.md) |
| `§860` | A diagnostic does not say which crate a homonymous trait comes from | [`bugs.md`](bugs.md) |
| `§861` | Two modules of the same crate cannot declare the same type name | [`features.md`](features.md) |
| `§864` | A struct or a method `pub(file)` declared further down the file cannot be found | [`bugs.md`](bugs.md) |
| `§865` | No `axle fix`: a syntax break is migrated by hand | [`tooling.md`](tooling.md) |
| `§866` | D2 "A+": what remains after `extends`, `impl Trait for X` and `E::from` | [`features.md`](features.md) |
| `§867` | No copy or growth of a generic `T[]`: each container redoes it by hand, element by element | [`features.md`](features.md) |
| `§868` | A generic valid for a value is refused (E0513) when instantiated with a class | [`features.md`](features.md) |
| `§869` | `if` is not an expression (D11, decided) | [`features.md`](features.md) |
| `§870` | `Trait::m(s)` consumes a struct | [`features.md`](features.md) |
| `§872` | Safe numerics: finish the batch, `+ - *` stays in a loop | [`features.md`](features.md) |
| `§873` | LICM: `contains_refused_trap` keeps a `_ => {}` arm on `HirExprKind` | [`features.md`](features.md) |
| `§874` | Two gates build a `CheckedIntNarrowing` | [`features.md`](features.md) |
| `§875` | Methods on the value read in `hir_analyses/bounds/range` | [`features.md`](features.md) |
| `§876` | The `HirType::Bounded { .. }` arms added by hand | [`features.md`](features.md) |
| `§877` | `test_find_axle_lib_exhausted_search_reports_every_step` depends on the state of `target/` | [`tooling.md`](tooling.md) |
| `§880` | Informational wording-conformance report for the sema diagnostic factories | [`tooling.md`](tooling.md) |
| `§881` | Several folders of `hir_builder` and `hir_codegen` are named for a mix of subjects, and `hir_builder/expr` holds 110 files | [`refactor.md`](refactor.md) |
| `§882` | `HirStmt` has no identity, and desugared statements keep no origin mark | [`refactor.md`](refactor.md) |
| `§883` | Final Linux executables bind external calls lazily: no opt-in `-z now`, `-fno-plt`, or explicit RELRO | [`optimisations.md`](optimisations.md) |
| `§884` | The ICF section partitioning is gated on Linux, while the `--icf` flag is passed on every non-macOS ELF | [`perf.md`](perf.md) |
| `§885` | Read-only constants are not partitioned, so dead stdlib constants survive `--gc-sections` | [`perf.md`](perf.md) |
| `§886` | `main` keeps default visibility, so it is exported in `.dynsym` | [`perf.md`](perf.md) |
| `§887` | The Rust staticlibs rely on rustc's default function and data sections | [`perf.md`](perf.md) |
| `§888` | No observability for what `--gc-sections` removes | [`perf.md`](perf.md) |
| `§889` | The internalisation knob is off by default: a binary path that forgets it emits external user functions | [`refactor.md`](refactor.md) |
| `§890` | A `match` over dense integers or enum tags lowers to a compare cascade, not to an LLVM `switch` | [`optimisations.md`](optimisations.md) |
| `§891` | A `match` arm carries no branch weight, so its cold arms are laid out as likely | [`perf.md`](perf.md) |
| `§892` | The refcount null-skip branch is not weighted | [`perf.md`](perf.md) |
| `§893` | The `switch` of the enum drop and of the trait dispatch carries no weight (deferred) | [`perf.md`](perf.md) |
| `§894` | A `tail` call is not a guarantee: mutual tail recursion grows the stack on every backend level | [`perf.md`](perf.md) |
| `§895` | Indirect calls in tail position are never marked `tail` | [`perf.md`](perf.md) |
| `§896` | The `Stack` closure tier is safe only if the escape analysis is complete; two escape routes have no sample | [`refactor.md`](refactor.md) |
| `§897` | The enum discriminant is not cross-checked against the payload variant in codegen, and the union alignment coupling is implicit | [`refactor.md`](refactor.md) |
| `§898` | A user downcast (`as`) is trusted at run time: no compile_fail sample holds the reassignment between the `is` proof and the cast | [`refactor.md`](refactor.md) |
| `§899` | The tier of a stack-promoted value is pinned only by a comment; no single `tier_of(alloc_expr)` door guards it against `type_tier()` | [`refactor.md`](refactor.md) |
| `§900` | "Can this operand be duplicated, reordered or dropped?" is answered by six local deciders that accept different shapes | [`refactor.md`](refactor.md) |
| `§901` | `ctor_inline` decides on a pre-splice escape verdict that the post-splice run may reverse | [`refactor.md`](refactor.md) |
| `§903` | The `DefScan` write scan classifies writes by hand instead of `ExprWrite` | [`refactor.md`](refactor.md) |
| `§904` | The `synchronized` monitor exclusion keys its sets on bare `u32` ids | [`refactor.md`](refactor.md) |
| `§908` | Record the `===` decision in the decisions register (review D8 is superseded by §582) | [`docs.md`](docs.md) |
| `§909` | Read-only handle: `Shared<readonly T>` (write through a shared handle is unchecked) | [`features.md`](features.md) |
| `§910` | `--emit=ownership` flow view and the `strict-ownership` lint (move and tier visibility) | [`tooling.md`](tooling.md) |
| `§911` | One copy verb `copy x` for every copyable type (class, array, `Shared`, `string`) | [`features.md`](features.md) |
| `§912` | Rounding family: one name per op (`round`, `floor`, `ceil`, `trunc`) instead of `floorToInt` / `ceilToInt` / `truncToInt` | [`features.md`](features.md) |
| `§913` | `const` as a local binding (`const x : T = v;` inside a body is refused) | [`features.md`](features.md) |
| `§914` | Parser scoria: nested type declarations (E0705), or-pattern bindings (E0001), `>>>=` lexed | [`features.md`](features.md) |
| `§915` | A `share` under a condition, or a `drop` nested in a `defer` of a reassigned name, leaks on the path that skips it | [`bugs.md`](bugs.md) |
| `§916` | An element passed to an `async fn` is judged by the sync argument rule, which ends at the call and not at the `await` | [`bugs.md`](bugs.md) |
| `§917` | A whole-field copy held in a local stays disqualified only if the holder's release is counted as a store of the field | [`bugs.md`](bugs.md) |
| `§918` | A copy inside a carried generic body may not be counted as a holder by the field plan | [`bugs.md`](bugs.md) |
| `§919` | The ownership decision centre's planned guards are not written, and the Counted balance has no pinned relation to the decision table | [`refactor.md`](refactor.md) |
| `§920` | A `match` on an enum is a chain of tests, not a jump table | [`optimisations.md`](optimisations.md) |
| `§921` | No devirtualisation on sealed classes | [`optimisations.md`](optimisations.md) |
| `§922` | No profile-guided optimisation (PGO) input is consumed | [`optimisations.md`](optimisations.md) |
| `§923` | The perf/debug guide does not describe the introspection surface | [`docs.md`](docs.md) |
| `§930` | Inline: a purity gate on the arguments of a substituted call | [`perf.md`](perf.md) |
| `§931` | Auto-vectorisation: strided and gather accesses need a gather vector op | [`perf.md`](perf.md) |
| `§932` | Auto-vectorisation: widening lane-wise conversions need a conversion vector op | [`perf.md`](perf.md) |
| `§933` | Array fill: the `ArrayFill` statement has no `lower_mode`, so every fill lowers the same way | [`perf.md`](perf.md) |
| `§934` | Array copy: a parameter-to-parameter copy is never `memcpy`, because the alias map does not read the `noalias` fact | [`perf.md`](perf.md) |
| `§935` | Allocation tiers: an arena allocation whose container is stack-promotable never reaches the stack | [`perf.md`](perf.md) |
| `§936` | Allocation tiers: `ArrayRepeat` with a non-byte-replicable fill cannot take the stack path | [`perf.md`](perf.md) |
| `§937` | Allocation tiers: the arena pass skips lambda bodies because their capture set is opaque | [`perf.md`](perf.md) |
| `§938` | Trait dispatch: a `switch` over the receiver's type tag where a per-trait vtable array would do | [`perf.md`](perf.md) |
| `§939` | For-of over a nullable range is rejected by a shape test that peels nothing | [`perf.md`](perf.md) |
| `§940` | Array element storage: a debug-only guard that the storage type agrees with the HIR mapping | [`perf.md`](perf.md) |
| `§941` | Loop exits re-emit the unwind steps by hand instead of reading the function-exit list | [`refactor.md`](refactor.md) |
| `§943` | String-free calls are repeated in five codegen sites instead of one helper | [`refactor.md`](refactor.md) |
| `§944` | A parameter array aliased by a non-`own` local: no evidence yet whether it is rejected | [`bugs.md`](bugs.md) |
| `§945` | Two codegen watchdogs guard the single unwind chain and the single refcount release | [`tooling.md`](tooling.md) |
| `§946` | `LoopShape` stamped by sema: affine, strided, random-access or generic loops | [`refactor.md`](refactor.md) |
| `§947` | Files over the 450-line guideline in codegen are split for readability, not for a gate | [`refactor.md`](refactor.md) |
| `§948` | Field and class annotations are parsed and dropped: no ORM, no reflection by annotation | [`features.md`](features.md) |
| `§949` | `analyses_run` is an untyped bit: "not yet analysed" reads as "analysed and negative" | [`refactor.md`](refactor.md) |
| `§950` | `@vectorize` / `@unroll` still travel as a type copied through 23 files, outside the annotation engine | [`refactor.md`](refactor.md) |
| `§951` | Annotation names of the statement parser are literals outside the annotation table | [`refactor.md`](refactor.md) |
| `§952` | Compiler facts are read through dedicated fields, not through one uniform attribute access | [`refactor.md`](refactor.md) |
| `§953` | Arena chunks have a fixed 64 KiB size: a scope above it makes a cascade of chunk allocations | [`perf.md`](perf.md) |
| `§954` | The arena freelist keeps at most 8 chunks: a loop over a larger scope re-allocates the excess every iteration | [`perf.md`](perf.md) |
| `§956` | `synchronized` re-entrance pays the registry round trip; the lock word should live in the object | [`perf.md`](perf.md) |
| `§957` | `StringBuilder`: a float and a boolean go through throw-away strings, and there is no capacity constructor | [`perf.md`](perf.md) |
| `§958` | The map's growth check runs before the key probe, so an overwrite at the load threshold grows the table for nothing | [`perf.md`](perf.md) |
| `§959` | A new `HashMap` allocates three arrays at construction, even when it stays empty | [`perf.md`](perf.md) |
| `§960` | The SIMD probe loop is copied in seven methods of the map; a shared helper is blocked by a memory-ownership rule | [`perf.md`](perf.md) |
| `§961` | The MCP envelope publishes no deterministic fingerprint, so the anti-loop guard and the content-addressed cache cannot exist | [`tooling.md`](tooling.md) |
| `§962` | The MCP read parameters `format`, `select`, `cursor`, `depth` are not implemented | [`tooling.md`](tooling.md) |
| `§963` | `axle check` has no `--format json`; only `axle bench` does | [`tooling.md`](tooling.md) |
| `§964` | `fuzz_sema` reproducer for a duplicate `HirNodeId` (I-SEMA-5) is not minted | [`bugs.md`](bugs.md) |
| `§965` | The three `fuzz_runtime_*` targets are not wired into a CI job | [`tooling.md`](tooling.md) |
| `§966` | The LSP lists the loop hints `vectorize` / `unroll` a second time, beside the parser's literals | [`refactor.md`](refactor.md) |
| `§967` | `AnalysesRun` still declares one hand-written bit per analysis beside the schedule table | [`refactor.md`](refactor.md) |
| `§970` | The concurrency join and channel surface is not built: `TaskGroup`, `Task` combinators, generic `Chan<T>` with sender counting | [`features.md`](features.md) |
| `§971` | No supervisor for a blocking FFI call, no FFI stack switch, no user-level cancellation | [`features.md`](features.md) |
| `§972` | `synchronized (a, b)` is refused; the shipped `Thread` lacks the spec's surface (priority, pin, name) | [`features.md`](features.md) |
| `§973` | Design targets without a measurement: per-task memory ceiling, carrier local queues | [`perf.md`](perf.md) |
| `§974` | The agent-tooling programme is unbuilt: doc generation, scaffolding, the project graph and the Architecture Guard exist only in draft specs | [`tooling.md`](tooling.md) |
| `§975` | Function ids and string ids are not stable across edits | [`refactor.md`](refactor.md) |
| `§976` | `LowerCtx` is passed whole to every lowering function | [`refactor.md`](refactor.md) |
| `§977` | Codegen is split per unit, not per function, and `mcg.functions` is keyed by index | [`tooling.md`](tooling.md) |
| `§978` | Inputs of the query system are not fingerprintable: options, handle classes, no `StableHash` | [`refactor.md`](refactor.md) |
| `§979` | The driver owns process-wide and per-call state the cache would have to share | [`refactor.md`](refactor.md) |
| `§980` | Inline LLVM IR block `llvm<T>(…) { … }` inside `unsafe` | [`features.md`](features.md) |
| `§981` | A `class` override is silently bypassed when the receiver is statically typed as the base | [`bugs.md`](bugs.md) |
| `§982` | A class store into a nullable field leaves the source readable, a store into a non-null field moves it | [`bugs.md`](bugs.md) |
| `§984` | `T[]` aliases on assignment while `T[N]` copies: one rule, or a documented split | [`features.md`](features.md) |
| `§986` | A mutable global imported from a dependency is not refused as a constant | [`bugs.md`](bugs.md) |
| `§987` | A user function that wraps `panicMsg` is not known never to return | [`bugs.md`](bugs.md) |
| `§989` | Six `control_flow/` samples have no `EXPECTED_EXIT`, so their exit code is not held | [`tooling.md`](tooling.md) |
| `§991` | `use` gives a module and a symbol the same syntax; the reader needs the module list to tell them apart | [`features.md`](features.md) |
| `§992` | `Console::println` duplicates the prelude `println` | [`features.md`](features.md) |
| `§993` | Annotation pages do not say what happens when the annotation is left out | [`features.md`](features.md) |
| `§994` | `s.length` counts code points and `s.byteLength` counts bytes: the short word is the surprising one | [`features.md`](features.md) |
| `§995` | File-level `const` is a synonym of `let` at the same level: remove `const` | [`features.md`](features.md) |
| `§996` | `Random`, `Async`, `Float`, `Char`, `Console` are namespaces dressed as classes | [`features.md`](features.md) |
| `§997` | `i64` has no octal rendering, while `i32` has `toHex`, `toBin` and `toOct` | [`features.md`](features.md) |
| `§998` | Collections name the same act differently: `length` property against `size()` method, and `dispose()` meaning a logical clear | [`features.md`](features.md) |
| `§999` | `ArrayList`, `HashMap`, `HashSet` and `Path` need an import in every file, while `Future` is in the prelude | [`features.md`](features.md) |
| `§1000` | Declarative refinement contracts (`@requires`, `@ensures`, `@non_null_when`) checked by the flow engine | [`features.md`](features.md) |
| `§1002` | Type aliases are not transparent: `type UserId = i64;` builds a one-field struct | [`features.md`](features.md) |
| `§1003` | `@derive` is refused on a `struct`, so value types such as `Vec3`, `Mat4` and `Rect` get no derived `equals` | [`features.md`](features.md) |
| `§1004` | Failure channels and mutation return conventions are not one rule: an index fails four ways, and containers return four kinds of result | [`features.md`](features.md) |
| `§1005` | Several grammars say the same thing differently | [`features.md`](features.md) |
| `§1006` | A `use` is valid only while the last segment of its path is unique in the whole library | [`features.md`](features.md) |
| `§1007` | `mut` on several parameters does not promise exclusive writes, while the name reads as Rust's `&mut` | [`features.md`](features.md) |
| `§1008` | `join()` on a valid thread handle raises a checked exception on the happy path | [`features.md`](features.md) |
| `§1009` | `E0001` is used for eight unrelated diagnostics, so no editor or team can cite one | [`features.md`](features.md) |
| `§1010` | Writing to the console has four entry points for one verb, with no rule for choosing | [`features.md`](features.md) |
| `§1011` | `preserves_caller_locals` keeps the codegen caches across a scalar-argument call without proving that no global reaches a caller local | [`bugs.md`](bugs.md) |
| `§1012` | Four cleanup mechanisms with four scopes: `defer` per block, `finally` per construction, scope destructor, arena rewind | [`refactor.md`](refactor.md) |
| `§1013` | The out-of-memory policy differs by tier | [`bugs.md`](bugs.md) |
| `§1014` | `synchronized` on a `Shared<T>` locks the object's identity, not the type | [`features.md`](features.md) |
| `§1016` | A field assigned from a local array that then leaves scope is left dangling | [`bugs.md`](bugs.md) |
| `§1017` | `x86-64-v4`: a pivot search loop yields a garbage index | [`bugs.md`](bugs.md) |
| `§1018` | Two files of one package that import each other cannot see each other's struct fields | [`bugs.md`](bugs.md) |
| `§1019` | A module or directory named `f32` cannot appear in a `use` path | [`bugs.md`](bugs.md) |
| `§1020` | Two owned fields of a class cannot be swapped | [`bugs.md`](bugs.md) |
| `§1023` | A misspelt top-level manifest table is ignored without a diagnostic | [`tooling.md`](tooling.md) |
| `§1024` | `axle_mcp`: a stdin write failure is invisible in `exec`, the protocol version is echoed, and the sandbox root is shared by every user | [`tooling.md`](tooling.md) |
| `§1025` | `axle_lsp` re-analysis re-discovers the project on every settle, spawns one analysis per open document without coalescing, and allocates a line per position conversion | [`tooling.md`](tooling.md) |
| `§1026` | No lint holds the stdout discipline of `axle_lsp` or the identifier-span choice of its handlers | [`tooling.md`](tooling.md) |
| `§1027` | Ledger ids collide across files, and a heading form defeats lookup by `§` | [`tooling.md`](tooling.md) |
| `§1028` | `axle_own` reports a `StringBuilder` binding with no release | [`tooling.md`](tooling.md) |
| `§1030` | `handles::with` and `with_mut` are safe functions that dereference an arbitrary `i64` | [`bugs.md`](bugs.md) |
| `§1031` | The `HashMap` key is drawn from the same generator user code can read and reseed | [`bugs.md`](bugs.md) |
| `§1032` | `Pattern.matches` recompiles the pattern on every call and reads a compile error as `false`; `split` joins by newline | [`bugs.md`](bugs.md) |
| `§1033` | Two entropy paths and two fallback states in the stdlib natives | [`refactor.md`](refactor.md) |
| `§1034` | Two natives concatenate two strings | [`refactor.md`](refactor.md) |
| `§1035` | The native `AtomicI32` / `AtomicI64` / `AtomicBoolean` methods may be reached only as a fallback | [`refactor.md`](refactor.md) |
| `§1036` | The runtime and the natives still name `std::` for items that `core` or `alloc` hold | [`refactor.md`](refactor.md) |
| `§1037` | Rust natives that convert to Axle with no blocking feature | [`refactor.md`](refactor.md) |
| `§1038` | Small hygiene left in the runtime | [`refactor.md`](refactor.md) |
| `§1039` | No widening multiply (`mulhi`, a 128-bit product) in the language | [`features.md`](features.md) |
| `§1040` | No primitive that builds a string in place | [`features.md`](features.md) |
| `§1041` | `extern "C"` cannot import a C-variadic function | [`features.md`](features.md) |
| `§1042` | No `u16` buffer view for UTF-16 paths | [`features.md`](features.md) |
| `§1043` | A function cannot be compiled for a chosen CPU feature set | [`features.md`](features.md) |
| `§1044` | Doc and comment drift on stdlib handles and natives | [`docs.md`](docs.md) |
| `§1045` | Sema demands a `_new` symbol for a class it only calls static methods of | [`refactor.md`](refactor.md) |
| `§1046` | `padStart` / `padEnd` accept a pad target no ceiling refuses | [`bugs.md`](bugs.md) |
| `§1047` | A string above the payload bound is reported as out of memory | [`bugs.md`](bugs.md) |
| `§1048` | `Socket.read(0)` is read as one byte where the stream read refuses it | [`bugs.md`](bugs.md) |
| `§1049` | `System.getProperty` cannot tell an unset key from an empty value | [`bugs.md`](bugs.md) |
| `§1050` | Every `Random` instance is the one process-wide stream, and `seed` reseeds them all | [`bugs.md`](bugs.md) |
| `§1051` | `stringFromBytesRaw` hands an interior NUL to `AxleString::build`, whose contract says NUL-free | [`bugs.md`](bugs.md) |
| `§1052` | `mem/arena/legacy.rs` keeps whole-pool entry points no compiled program calls | [`refactor.md`](refactor.md) |
| `§1053` | A diagnostic or profile build grows without bound on a long program | [`refactor.md`](refactor.md) |
| `§1054` | The text natives repeat work Axle already does, and their parse refusals are inline and unbounded | [`refactor.md`](refactor.md) |
| `§1055` | The runtime's panic containment does not run in the shipped archives | [`bugs.md`](bugs.md) |
| `§1056` | Runtime doors that hide a refusal or trust a pointer | [`bugs.md`](bugs.md) |
| `§1057` | The stats shims count before the allocation succeeds, and the profile hooks are unproven under the tracker | [`bugs.md`](bugs.md) |
| `§1058` | `axle_tls` and the reactor: deadlines and re-arms that do not do what the surface says | [`bugs.md`](bugs.md) |
| `§1059` | `std::io`: a NUL cuts a written line, a read error reads as end of input, a pipe has no size | [`bugs.md`](bugs.md) |
| `§1060` | `std::text`: quoting, JSON numbers, version, offsets and base64 strictness answer against their docs | [`bugs.md`](bugs.md) |
| `§1061` | `std::sys`: a long argument reads as empty, a long path reads as empty, `Process` loses its child | [`bugs.md`](bugs.md) |
| `§1062` | `std::time` and `std::net`: a recursion on `i64::MIN`, probes that multiply a deadline, closes that declare what they never raise | [`bugs.md`](bugs.md) |
| `§1063` | The stdlib build script checks less than it claims, and folds an enum discriminant with a wrapping shift | [`bugs.md`](bugs.md) |
| `§1064` | Runtime hygiene, third pass | [`refactor.md`](refactor.md) |
| `§1065` | Dead surface and doubled rules in the stdlib `.axle` files | [`refactor.md`](refactor.md) |
| `§1066` | No `i32` bit-reverse or rotate builtin, no float to integer bit cast, no string to pointer decay | [`features.md`](features.md) |
| `§1067` | A generic `T` cannot require `Hashable`, so `hash_key` cannot be written for `i32` and `i64` in Axle | [`features.md`](features.md) |
| `§1068` | The runtime cannot call Axle code, so its pure logic stays Rust | [`features.md`](features.md) |
| `§1069` | The sema kernel's doors lean on a precondition the caller keeps, or truncate an id | [`refactor.md`](refactor.md) |
| `§1070` | Doors of the LLVM kernel accept what they cannot prove | [`refactor.md`](refactor.md) |
| `§1071` | Codegen lowerers answer a quiet default where a refusal is due | [`refactor.md`](refactor.md) |
| `§1072` | A `void` call is accepted as a call argument and as the arm of a value `match` | [`bugs.md`](bugs.md) |
| `§1073` | A `catch` of a pointer-like non-class type is accepted silently | [`bugs.md`](bugs.md) |
| `§1075` | Sema doors that answer a quiet default, a second spelling, or a hole nobody pins | [`refactor.md`](refactor.md) |
| `§1076` | No shared-library output: an Axle library cannot be loaded by a host that loads DLLs | [`features.md`](features.md) |
| `§1079` | isLoopback answers false for loopback spellings the connection resolves | [`bugs.md`](bugs.md) |
| `§1081` | A TLS close without close-notify is read as a normal end of an EOF-delimited HTTP body | [`bugs.md`](bugs.md) |
| `§1082` | The HTTP client has no default timeout, and a timeout bounds each read, not the exchange | [`bugs.md`](bugs.md) |
| `§1085` | A completed IO future that is cancelled never releases its result | [`bugs.md`](bugs.md) |
| `§1087` | The offload pool queue is unbounded and cancelling a future leaves its job queued | [`bugs.md`](bugs.md) |
| `§1103` | A redirect's absolute Location is read after the response that owned it is released | [`bugs.md`](bugs.md) |
| `§1131` | A trait bound on a generic free function does not make the trait's methods callable | [`bugs.md`](bugs.md) |
| `§1136` | `await spawn f(x).timeout(ms)` is refused with E0015 on the task's result type, not on the precedence that caused it | [`bugs.md`](bugs.md) |
| `§1137` | Colorless concurrency (umbrella) | [`colorless-concurrency.md`](colorless-concurrency.md) |
| `§1141` | A `synchronized` block cannot make a coroutine wait | [`colorless-concurrency.md`](colorless-concurrency.md) |
| `§1145` | `machine_lowering` cannot cut a `defer`, a `finally` or an arena | [`colorless-concurrency.md`](colorless-concurrency.md) |
| `§1150` | The idle-task baseline is Windows-only and has no waiting-connection half | [`colorless-concurrency.md`](colorless-concurrency.md) |
| `§1091` | A pushed release tag still starts a signed release with no protected environment | [`tooling.md`](tooling.md) |
| `§1093` | Release artifacts carry unsigned checksums, no provenance, and a missing GPG key only warns | [`tooling.md`](tooling.md) |
| `§1095` | Build tools and base images are downloaded without an integrity check | [`tooling.md`](tooling.md) |
| `§1105` | The fact layer's tests lower sources through a second harness with a narrower prelude | [`tooling.md`](tooling.md) |
| `§1106` | Findings of the `main..dev` review that are not yet closed | [`refactor.md`](refactor.md) |
| `§1108` | A bounds precheck on a `While`/`DoWhile`/`ForOf` is never discharged relationally | [`perf.md`](perf.md) |
| `§1109` | The lane indices of `gather(buf, i0, …)` carry no bounds or signedness verdict, so every lane is checked | [`perf.md`](perf.md) |
| `§1110` | A lane of a vector masked as a whole indexes a table whose length is prechecked, and the guard stays | [`perf.md`](perf.md) |
| `§1111` | A `for (i of 0..n)` counter is not proved non-negative after an `n < 0` exit: the inventory keeps the guard, and `-O1` pays it | [`perf.md`](perf.md) |
| `§1112` | An index `i * n + j` is proved by a precheck redone at every turn of the outer loop, not once before it | [`perf.md`](perf.md) |
| `§1113` | `getUnchecked` has no switch that makes it checked again | [`features.md`](features.md) |
| `§1114` | A field allocated with a constant count in a generic class has no known length, so a table class cannot be generic over its element | [`perf.md`](perf.md) |
| `§1115` | A function that returns an owned value cannot be entered by a switch, so a hot caller pays the switch and an opaque call at every pass | [`perf.md`](perf.md) |
| `§1120` | A hot loop whose body is too large to inline still has its cold hit tails inlined into it by LLVM, and the loop-carried state spills to the stack | [`perf.md`](perf.md) |
| `§1121` | A loop re-reads what does not change: an array length, a guard on a second array, a result returned through fields | [`perf.md`](perf.md) |
| `§1122` | A large result is copied field by field | [`perf.md`](perf.md) |
| `§1123` | `v as i32` used as a floor costs nine instructions, and an `f32` compared with an inexact literal is widened to `f64` | [`perf.md`](perf.md) |
| `§1124` | Scalar shading code is compiled for the baseline x86-64-v2 only, and the per-CPU copies cover vector loops alone | [`perf.md`](perf.md) |
| `§1125` | With eight codegen units the dev build emits about 1.8 times the machine code of the installed compiler for the same program | [`perf.md`](perf.md) |
| `§1126` | The cost of `simd_multiversion` on a large project is not measured | [`perf.md`](perf.md) |
| `§1127` | `getUnchecked` is reserved at both ends, so a library cannot re-export it for use in an expression | [`features.md`](features.md) |
| `§1128` | `Mem` has no element-typed views of its own blocks | [`features.md`](features.md) |
| `§1132` | `as` truncates, wraps or saturates, while `T::from`, `T::clamp` and `T::exact` already name the lossy case | [`features.md`](features.md) |
| `§1133` | Starting an OS thread that nobody joins, and joining several, have no written spelling | [`features.md`](features.md) |
| `§1134` | The low-level surface stops at `ptr<T>`: no layout annotation, no alignment annotation, no masked value type | [`features.md`](features.md) |
| `§1130` | A `while (i <= n)` whose `n` the call sites bound is runtime-unrolled with a remainder: the ceiling `short_trip` proves arrives after `loop_unroll` decided | [`perf.md`](perf.md) |
| `§1135` | An `await` drops every length guard, including those over a local array no other task can reach | [`perf.md`](perf.md) |
| `§1153` | `@float(strict)` is lost when a small function is inlined into a caller of another mode | [`bugs.md`](bugs.md) |
| `§1154` | No float mode for a whole package: `strict` is written function by function | [`features.md`](features.md) |
| `§1155` | A panic in one task ends the whole process: nothing contains it | [`features.md`](features.md) |
| `§1156` | `ServerSocket` listens on loopback only: no Axle program can serve another machine | [`features.md`](features.md) |
| `§1157` | TLS is client-only: no server side, no client certificate, no private authority | [`features.md`](features.md) |
| `§1158` | No UDP socket | [`features.md`](features.md) |
| `§1159` | `std/crypto` does not exist: no SHA, HMAC, AES, secure random or big integers | [`features.md`](features.md) |
| `§1160` | Diagnostics are drawn for a human eye: consolidate them for an agent | [`tooling.md`](tooling.md) |
| `§1161` | No MCP server for people who write Axle: it is not shipped, and nothing asks the language server | [`tooling.md`](tooling.md) |
| `§1162` | A top-level constant cannot be an array, nor two constant strings joined | [`features.md`](features.md) |
| `§1165` | `1 << n` in an `i64` context shifts 32 bits: the constant form is right, the variable form is silently wrong | [`bugs.md`](bugs.md) |
| `§1166` | A generic class built inside a generic `Thread::run` entry fails LLVM verification | [`bugs.md`](bugs.md) |
| `§1167` | `ArrayList<Shared<Slot<K>>>` in a generic method, with a `spawn` on its elements, breaks codegen (`store_at`) | [`bugs.md`](bugs.md) |
| `§1168` | A class with a base class never frees the array a field assignment replaces | [`bugs.md`](bugs.md) |
| `§1169` | A generic class that implements a trait cannot be passed as that trait | [`bugs.md`](bugs.md) |
| `§1170` | A static call on a generic class does not parse as a statement | [`bugs.md`](bugs.md) |
| `§1172` | Ten shapes of plain code whose objects are never freed | [`bugs.md`](bugs.md) |
| `§1173` | A string literal holding `\0` stops codegen with an internal error | [`bugs.md`](bugs.md) |
| `§1174` | `new S()` on a struct zero-fills and ignores the field defaults | [`bugs.md`](bugs.md) |
| `§1175` | An `own` parameter is not dropped when a callee's error leaves the function | [`bugs.md`](bugs.md) |
| `§1176` | Overwriting an element of a `Shared<T>[]` does not release the old one | [`bugs.md`](bugs.md) |
| `§1177` | A function that assigns a field from its `own` parameter in two places stops the field freeing what it replaces | [`bugs.md`](bugs.md) |
| `§1180` | A string built from a field of a factory-made object leaks the object | [`bugs.md`](bugs.md) |
| `§1181` | Whether an array frees its class elements depends on how each value reached it | [`bugs.md`](bugs.md) |
| `§1182` | `getMessage()` leaks one block per catch below `-O3` | [`bugs.md`](bugs.md) |
| `§1183` | `ArrayList<Shared<T>>` as a field type is refused | [`bugs.md`](bugs.md) |
| `§1184` | A value-returning body that ends in a void call passes `check` and breaks codegen | [`bugs.md`](bugs.md) |
| `§1185` | `fmt` refuses `exception X extends Exception`, which `check` accepts | [`bugs.md`](bugs.md) |
| `§1186` | A raise that leaves the body before the await leaks what it lent to the task | [`colorless-concurrency.md`](colorless-concurrency.md) |
| `§1187` | `Walker::for_function` derives every fact of `drop_insertion` in one body | [`refactor.md`](refactor.md) |
| `§1188` | An object made for a call awaited with a `.timeout(ms)` leaks when the result may name it | [`colorless-concurrency.md`](colorless-concurrency.md) |
| `§1189` | A runtime-built `string` is never freed in fourteen plain shapes | [`bugs.md`](bugs.md) |
| `§1190` | An atomic held by a class field is never freed | [`bugs.md`](bugs.md) |
| `§1192` | An `own` parameter returned on one path only is never freed on the other | [`bugs.md`](bugs.md) |
| `§1194` | An enum or a closure held by an abandoned task keeps what it owns | [`bugs.md`](bugs.md) |
| `§1199` | A choice between two owners still leaks when it is returned, or held in an enum | [`bugs.md`](bugs.md) |
| `§1210` | A named object is leaked when a cleanup raises over its `return` | [`bugs.md`](bugs.md) |
| `§1201` | A field of type `B : Port` cannot be passed where a `Port` is expected | [`bugs.md`](bugs.md) |
| `§1202` | A generic class given as argument to a generic trait loses its own arguments | [`bugs.md`](bugs.md) |
| `§1203` | An owned local is never freed when the function returns through a ternary, or returns what a call made from it | [`bugs.md`](bugs.md) |
| `§1204` | A class field read into a local anywhere is never freed again when it is replaced | [`bugs.md`](bugs.md) |
| `§1212` | One checked nullable stored in an array, and no element is freed any more | [`bugs.md`](bugs.md) |
| `§1213` | `field?.method()` on a method that returns nothing stops the build with a codegen error | [`bugs.md`](bugs.md) |
| `§1214` | A method that takes a generic instance cannot be called from a method declared above it | [`bugs.md`](bugs.md) |
| `§1215` | `axle check --deep` fails with codegen errors on an `ArrayList` of a `std::concurrent` class, though the program builds | [`bugs.md`](bugs.md) |
| `§1216` | A class local lent to a call is never freed when the function returns the `enum` that call made | [`bugs.md`](bugs.md) |
| `§1217` | A class local assigned to a nullable local that the function returns is never freed | [`bugs.md`](bugs.md) |
| `§1219` | An array literal kept in a local and returned is released by nobody | [`bugs.md`](bugs.md) |
| `§1220` | An `https://` exchange blocks the carrier that runs its task | [`bugs.md`](bugs.md) |
| `§1221` | A `Shared` made by a getter and passed straight to a method that stores it is never released | [`bugs.md`](bugs.md) |
| `§1222` | An object made by a method call and passed straight as an argument, in a constructor, is never freed | [`bugs.md`](bugs.md) |
| `§1223` | A local array of `enum` values is never freed when the function returns one of its elements | [`bugs.md`](bugs.md) |
| `§1224` | A `Shared` local lent to a call whose struct result is returned at once is never released | [`bugs.md`](bugs.md) |
| `§1226` | The leaks the ownership journeys pin, reduced | [`bugs.md`](bugs.md) |
| `§1227` | A second name of an object given away still reads it | [`bugs.md`](bugs.md) |
| `§1228` | A store between owners in a loop header stops the build | [`bugs.md`](bugs.md) |
| `§1229` | What a loop that mixes two owners still leaks | [`bugs.md`](bugs.md) |
| `§1230` | Four ownership leaks met while fixing others | [`bugs.md`](bugs.md) |
| `§1231` | A nullable function cannot be called after its null check | [`bugs.md`](bugs.md) |
| `§1232` | The live blocks of `--alloc-stats` do not say which line allocated them | [`tooling.md`](tooling.md) |
| `§1195` | A `string` has no word read: eight `byteAt` are eight loads and sixteen tests | [`perf.md`](perf.md) |
| `§1196` | No carry-less multiply, and no way for a program to ask what the processor has | [`features.md`](features.md) |
| `§1197` | `shuffle` takes only a constant mask: no byte permutation chosen at run time | [`features.md`](features.md) |
| `§1233` | A `match` whose arms return, in a function that answers `T \| null`, fails LLVM verification | [`bugs.md`](bugs.md) |
| `§1234` | Making and dropping an array costs time in proportion to its size, a hundred times the C cost at 8 KiB | [`perf.md`](perf.md) |
| `§1235` | A loop that leaves at the first match is never vectorised: search, equality, first difference | [`perf.md`](perf.md) |
| `§1236` | A method loop that reads `self.w` and stores through `self.out[i]` stays scalar: five times slower than with two locals | [`perf.md`](perf.md) |
| `§1237` | A `string` does not remember its hash: a map lookup reads the whole key again each time | [`perf.md`](perf.md) |
| `§1238` | Two stores side by side, `out[2 * i]` and `out[2 * i + 1]`, are not vectorised: ten times slower than an interleaving shuffle | [`perf.md`](perf.md) |
| `§1239` | A division by a number that does not change in the loop is done in full at every turn | [`perf.md`](perf.md) |
| `§1240` | A graph of objects dropped together is released one block at a time | [`perf.md`](perf.md) |
| `§1241` | An array filled whole by a copy loop is zeroed first | [`perf.md`](perf.md) |
| `§1242` | The position of the least element, and a copy in reverse order, are left to scalar code | [`perf.md`](perf.md) |
| `§1243` | A loop that copies an array of `Shared` becomes a raw copy that counts no reference: the handles are freed while in use | [`bugs.md`](bugs.md) |
| `§1244` | An object is never freed when the function returns the plain array copy one of its methods made | [`bugs.md`](bugs.md) |
| `§1245` | No MCP tool answers « what does the compiler make of this region, and what can go wrong there » with the project around it | [`tooling.md`](tooling.md) |
| `§1246` | The value a field held is never freed once any function names that field's value | [`bugs.md`](bugs.md) |
| `§1247` | Splitting into codegen units makes LLVM do several times the work: a server never finishes at the default | [`perf.md`](perf.md) |
| `§X8` | `axle test`: settle §74, and first decide where the tests run | [`tooling.md`](tooling.md) |
| `§X9` | Test profiles: environment, network redirection, servers to start | [`tooling.md`](tooling.md) |
| `§X13` | Agent evaluation suite, with ratchet | [`tooling.md`](tooling.md) |
| `§X12` | Cost and complexity exposed to agents: static facts, measurements, and §42 first | [`tooling.md`](tooling.md) |
| `§X1` | One tool declaration, two facades: settle §234 without duplicating the code | [`tooling.md`](tooling.md) |
| `§X2` | Tool outputs do not state their age: generalise §961 and §210 | [`tooling.md`](tooling.md) |
| `§X11` | MCP: anchoring families before analysis families | [`tooling.md`](tooling.md) |
| `§X20` | Docs and project memory: what can be computed is not written | [`tooling.md`](tooling.md) |
| `§X21` | Effects in public signatures, during the exceptions workstream | [`tooling.md`](tooling.md) |
| `§X22` | `view_expanded` and `context_pack`: verbosity on demand | [`tooling.md`](tooling.md) |
| `§X25` | Value-flow summaries: the building block of the design and performance reviews | [`tooling.md`](tooling.md) |
| `§X28` | Performance detectors: cache, vectorisation, without a trade-off in quality | [`tooling.md`](tooling.md) |
| `§X4` | Taxonomy of exit codes (completes §963) | [`tooling.md`](tooling.md) |
| `§X23` | findery × compiler: splitting by the parser, expansion by the graph | [`tooling.md`](tooling.md) |
| `§X24` | Designing architecture in Axle: sketches, layers, scenarios, conformance | [`tooling.md`](tooling.md) |
| `§X26` | Catalogue of design detectors | [`tooling.md`](tooling.md) |
| `§X27` | The improvement loop: convergence conditions | [`tooling.md`](tooling.md) |
| `§X29` | Aggregated findings prioritise the compiler's work | [`tooling.md`](tooling.md) |
| `§X30` | Splitting multi-agent work by graph partition | [`tooling.md`](tooling.md) |
| `§X3` | Two Salsa layers planned, one too many? (§7 and §15.2) | [`tooling.md`](tooling.md) |
| `§X17` | LSP: positions in UTF-16 code units | [`tooling.md`](tooling.md) |
| `§X5` | Package manager: git sources, lockfile, resolved graph | [`tooling.md`](tooling.md) |
| `§X7` | Check a library's semver with R9's machinery | [`tooling.md`](tooling.md) |
| `§X10` | `build` from an AST (template generation, SaaS) | [`tooling.md`](tooling.md) |
| `§X15` | Reproducible builds | [`tooling.md`](tooling.md) |
| `§X16` | MD5 in the stdlib | [`tooling.md`](tooling.md) |
| `§X18` | Toolchain pinned per project | [`tooling.md`](tooling.md) |
| `§X19` | Project templates from a git source | [`tooling.md`](tooling.md) |
| `§X14` | `llms.txt` and a condensed doc, held by `axle_doccheck` | [`tooling.md`](tooling.md) |

## How to add an entry

A new id, never reused — even if its previous holder is closed. The thematic file
receives the section, the table above receives its row.

What matters in an entry is not the description of the gap, it is **what blocks
it**: the missing prerequisite, the fact that sema does not stamp, the measurement that says
not to build it. An entry that only says "X would be nice" reads back in six months
without anyone knowing why nobody has done it.

And an entry that is closed goes away. History lives in `git log`; a ledger that keeps
what is done competes with the one that keeps what remains, and the reader no longer knows
which one they are in.

## Where the rest lives

| Path | Role |
|---|---|
| [`../audit/README.md`](../audit/README.md) | the audit campaigns, by theme — the argument behind a ledger line |
| `../docs/` | the compiler's internal specs (the design, not the remaining work) |
| `../../CLAUDE.md` | navigation, build, test, delegation |
| `../rules/CONVENTIONS.md` | the code constitution (CONV-001…044) |

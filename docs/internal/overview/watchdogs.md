# The watchdog suite — what each gate holds

**What it is.** The CI gates in `tools/watchdogs/`, one script per invariant, and
the harness that proves each one still looks for something. **Why it matters.**
A gate that never fails is decoration, so each gate has a rejecting and an
accepting fixture. **How to use it.** Find the invariant you touch in the table
below, then read the gate's header before changing its pattern.

The rule-to-mechanism mapping lives with the rules, in the `Enforcement:` line
each one carries in [`CONVENTIONS.md`](/.claude/rules/CONVENTIONS.md). This page
is the list a reader consults instead of `ls`.

Gates not tied to a single CONV. **Each one carries its own rationale in its
file header** — what it forbids, the bug that paid for it, and why it is
written the way it is. That is the copy to read and the copy to keep true;
this list exists so nothing is reachable only by `ls`.

| Gate | Holds |
|---|---|
| `axle_internal_lint` `unsupported-ratchet` | holds the count of `CodegenError::Unsupported` sites to a baseline in both directions — each site is a feature sema should have refused upstream with an E0xxx, and a removed site must lower the baseline |
| `check_layers.sh` | R-01…R-09: no `[dependencies]` edge reaches a higher layer, plus the enumerated edges a layer would allow and a role forbids (`axle_interval` and `axle_hir_core` name no `axle_sema_kernel`, `axle_hir_core` carries no span) |
| `check_l0_purity.sh` | R-09: the kernels name no Axle domain type |
| `check_layer_declaration.sh` | R-07: every library `lib.rs` declares its layer and its dependencies, cross-checked against the manifest. The declaration is the paragraph that starts at `Depends on:` and ends at the first blank `//!` line, so a header may wrap, and prose after it names nothing |
| `axle_internal_lint` `hir-read-outside-reading-surface` | `cg.hir` is reachable only from `axle_codegen_lowering/src/read/`, and so is any field of a `HirLocal` / `HirParameter` / `HirFunction` — the access-level half of CONV-001, anchored on the node's type rather than on how the value was obtained |
| `check_no_hir_stmt_walk_wildcard.sh` | a hand-rolled statement walk carries no `_` arm |
| `check_no_manual_full_hir_walk.sh` | and does not re-roll the visitor’s descent skeleton at all — a loop arm counts only when it binds its body, so an exhaustive one-level classifier passes |
| `axle_internal_lint` `raw-builder-in-codegen` | every IR op goes through the kernel’s guarded `FnBuilder`, and the one file that hands it onward is the door that builds one |
| `axle_internal_lint` `raw-cond-br-outside-region` | every two-way branch in `axle_codegen` is opened by a kernel region, never written by hand |
| `axle_internal_lint` `address-space-outside-kernel` | codegen asks the kernel for a pointer type rather than naming the address space — it is a target fact, and a device default that is not zero would have to be found again at every site that spelled it |
| `axle_internal_lint` `raw-llvm-handle-in-codegen` | codegen names no `AsValueRef` / `AsTypeRef` / `llvm_sys` — the raw handle is where an `unsafe` block, its safety argument and its bounds guard get re-derived beside the kernel copy that already holds them |
| `axle_internal_lint` `synth-fn-outside-region` | a function the compiler invents is opened by `SynthFn` — which declares it `Internal` and restores the caller's insertion point, the step whose omission emits the caller's next instruction into the helper and still verifies |
| `axle_internal_lint` `inkwell-does-not-grow` | no codegen folder names `inkwell` at all. The back end reaches LLVM through the kernel, so `inkwell` is absent from its manifest and a file naming it does not compile — what this holds is the import somebody adds back together with the manifest line that would make it build. Counted as **mentions**, not distinct types |
| `axle_internal_lint` `panicking-downcast` | no panicking inkwell downcast in codegen production |
| `axle_internal_lint` `object-emit-outside-door` | one place calls `TargetMachine::write_to_file`, and it verifies first |
| `axle_internal_lint` `lld-reached-outside-door` | one place calls LLD, and it is the kernel's door — reaching the shim directly skips the poison flag that stops a link running on state LLD declared spent |
| `axle_internal_lint` `linker-spawned-as-subprocess` | no linker binary is handed to `Command::new` — the linker is linked in, and spawning one again puts `lld-link` back on the user's `PATH` |
| `axle_internal_lint` `alloca-outside-entry` | every stack slot a generated function takes is opened through `ProgramCodegen::entry_slot` or `FnBuilder::slot_in_entry`, in the entry block — `mem2reg` promotes only entry-block `alloca`s, and one emitted in a loop body takes a fresh slot per iteration |
| `axle_internal_lint` `bulk-write-outside-facade` | a bulk write drops the value caches it invalidates, because that duty belongs to the write |
| `axle_internal_lint` `node-keyed-proof-table-in-codegen` | codegen reads no proof table keyed by `HirNodeId` |
| `axle_internal_lint` `blocker-has-no-producer` | every `Blocker` variant of the decision journal is filed by some pass, so a query for refusals cannot come back empty by omission |
| `axle_internal_lint` `runtime-attr-claim` | a runtime-attribute row does not claim `memory(none)` over a body that names a `static`, nor `willreturn` over one that calls through a handed value |
| `axle_internal_lint` `handle-slot-list-arity` | the `HirType` list the handle-slot contract tests sweep names every variant the classifier names |
| `check_no_local_id_in_metadata_label.sh` | a TBAA label is built from a name, never from an id that is minted per module |
| `axle_internal_lint` `int-to-ptr-sites` | a compiler-side `int_to_ptr` sits only where the `i64` is a real frontier — the user `Reinterpret` lowering, the `Abi64` frame/coroutine decode, the kernel door, and the three handle-as-address sites (`atomic`, `discard`, `await`). A new one is a line to read rather than a count nobody watches. The subject is a call expression, so `int_to_ptr` in a comment or in a diagnostic’s advice is not a finding, and a receiver rustfmt broke onto its own line is still the call |
| `axle_internal_lint` `dead-ssot-entry` | every `pub` entry of `axle_codegen`'s two SSOT tables — `labels/` and `error/msg/` — is named by a call site. They are `pub` items in `pub` modules, so `dead_code` never looks at them: when the last reader goes, the entry stays and the next reader of the table believes it describes a live emission path. A self-test beside the entry does not count as a reader. A rule of code rather than a gate of text: it reads the declarations off the syntax tree, so a `#[cfg(test)]` const is not a table entry |
| `check_hash_seed_before_use.sh` | the hash seed is stored in `main`’s prologue, before anything reads it |
| `check_pass_is_scheduled.sh` | a sema pass is a row of a pass table, not a statement in the driver |
| `check_agent_names_are_unique.sh` | every agent file under `.claude/agents/` declares a `name:` no other one declares. The name is the identity and the folders are organisation, so a duplicate resolves by read order and one of the two becomes unreachable — silently, because nothing at load time reports it and nothing says which of the two answered |
| `axle_internal_lint` `visibility-resolved-twice` | one resolver turns a rung into a verdict, so a field and a method cannot answer differently |
| `axle_internal_lint` `subject-has-no-producer` | every decision `Subject` is filed by at least one pass |
| `axle_internal_lint` `function-name-as-identity` | a function's name is not its identity — no `==` / `!=` on the `name` of an entry read from the program's function table. A name is shared by every instantiation of a generic family, by an overload set and by a synthesised stub, so an equality on it answers for whichever of them the table happened to list first. The rule is about the read from the table, not the word `name`: an AST node's, a class's and an annotation's name are compared the same way and there the name *is* the subject. A rule of code rather than a gate of text: the pass tracks which identifiers hold a table entry — a `let`, a `for`, a closure applied to the table — and asks the syntax tree, where a text scan would flag every `name ==` in the crate |
| `axle_internal_lint` `release-written-outside-door` | a release statement is spelled by `Release::statement_over` alone; a pattern that reads one is no finding |
| `check_release_filed_through_one_door.sh` | a release is granted only against a backing whose origin one door stated, a scope entry with no claim behind it is registered only at the listed doors, and an ownership trace (`"[own]`) is printed by `release_audit` alone |
| `check_platform_cross.sh` | the platform-bearing crates `cargo check` at each of the four triples the gate names — `x86_64-pc-windows-gnu`, `x86_64-unknown-linux-gnu`, `aarch64-unknown-linux-gnu` and `aarch64-pc-windows-msvc` — so an OS-specific import outside a seam fails the gate rather than the other platform. It also reads the triple out of the `stdlib.bc` / `runtime.bc` each build script wrote for that target and fails when it is not the target's: the build script runs on the host, and a blob compiled for the host is embedded in a compiler for another platform. It compiles each target and neither links nor runs one: for an architecture other than the host's it answers "the code compiles for that ABI", never "the code works there". It answers from a compiler run rather than a parse, so a triple `rustup` has not installed is reported as a skip and never counted as checked; the probe asks the toolchain the build itself uses (the `+…` the recipe pins, else the one `rust-toolchain.toml` resolves), because `rustup target list --installed` without `--toolchain` answers for rustup's default and a target present there and absent from the pinned toolchain fails the build with E0463. Under `AXLE_GATE_STRICT` a skip is itself the finding, because on a machine meant to answer the question the unread arm is the whole risk |
| `axle_internal_lint` `std-in-runtime-leaf` | the runtime leaf names no `std` OS entry point — one undefined `std` symbol in its object pulls `std`'s whole codegen unit into every compiled program, and no size check sees it, because the floor is all-or-nothing |
| `check_web_sites_ship_security_headers.sh` | each site under `web/apps/` ships nosniff, a referrer policy and `frame-ancestors` in `static/_headers`, and passes the shared CSP to SvelteKit |
| `check_workflows_pin_actions_by_commit.sh` | every external `uses:` in a workflow or composite action is a full commit SHA, and `.github/dependabot.yml` carries the `github-actions` ecosystem that moves the pins |
| `check_workflows_hold_least_privilege.sh` | no workflow-level `contents: write`, and no `github.ref_name` / `github.head_ref` inside a `run:` script, and no package fetched at run time (`npx`, `pnpm dlx`) |
| `axle_doccheck` `stale-inventory` | each area's `tree.md` module inventory is generated from the tree, and says so in line counts (production for a Rust tree, raw for the `.axle` surface) |
| `check_no_split_backtick_in_doc.sh` | no `` `…` `` span in a doc comment spans a line break — a span names a token, and a break inside one means the token was typed instead of named; a ``` fence is the exemption |
| `axle_internal_lint` `env-read-is-not-primed` | every environment read happens before a second thread exists. Each row of the pass's table pairs a reader file with the prime `os_thread::spawn` calls for it, The same rule holds the seam's shape: it declares no `pub` bare read, and a cache is built only in a `static`. The table is held to the code: a row whose file is gone, or no longer reads the environment, fails — a row is a licence to read, and a stale one lets an unprimed read return under its path |
| `check_facade_delegates.sh` | a stateless façade class delegates rather than re-declaring an FFI symbol |
| `axle_internal_lint` `single-libc-binding` | one `@link(symbol = …)` per libc symbol, under `ffi/` |
| `axle_internal_lint` `vestigial-handle` | a `handle : i64` field only lives on a real handle class |
| `check_handle_release_is_compiler_owned.sh` | a handle class’s registration is released by `__release`, once, by the compiler — never by the idempotent `close()` |
| `check_staticlib_set_is_complete.sh` | a build line that assembles the Axle archives names every stem `abi::libraries` declares — a job that links programs with a subset fails at `RuntimeLibNotFound` |
| `check_staticlib_toolchain_is_pinned.sh` | the archives on disk carry the toolchain their directory pins — the ordinary profiles `rust-toolchain.toml`'s, `release-libs` the nightly `tools/scripts/build-libs.sh` names. Cargo calls a pre-bump archive fresh, and a mixed set still links, so nothing else notices that every program is linking code the tree no longer holds |
| `check_toolchain_llvm_matches.sh` | the `rust-toolchain.toml` pin, the dated nightly `tools/scripts/build-libs.sh` names, and the LLVM `axle_codegen` links all carry one major — a divergence still links (the archives carry native COFF beside their bitcode) and only stops cross-language LTO, silently |
| `check_program_tables_pushed_through_one_door.sh` | `HirProgram::{functions,types,globals}` grow only through `push_*`, which mints the id from the table length — the append-only half of CONV-027. A direct `.push` on the `pub` field is the one write that can compute its own id and shift a slot every consumer has indexed |
| `axle_internal_lint` `runtime-module-cycle` | no two top-level modules of `axle_runtime` name each other in production code — every mention of `crate::<module>`, or of a name the crate root re-exports from a module, in a `use` tree, an expression, a type or a macro body, read off the syntax tree through the module tree `lib.rs` declares, so a file counts for the module that owns it (`#[path]` included) and test-gated code is no edge. A pair already present is a row of the pass's `LISTED` table with the reason it exists, and the table only shrinks: a new pair fails, and so does a listed pair no code names any more. A file the module tree does not reach, or an empty graph, is reported rather than certified. Nothing else stops two modules of one crate growing a mutual edge, because the compiler accepts it. A rule of code rather than a gate of text: the parse sees no edge in a comment or a string literal, where a text scan would count every `crate::<module>` spelled there |
| `axle_internal_lint` `hir-module-direction` | no top-level module of `axle_hir_core` or of `axle_hir` reads one in a layer above its own. The pass holds one table per crate, lowest first: `CORE_LAYERS` (identities, positions, operators and names; the stamp; the type language; the verdicts, static tables and decision journal) and `HIR_LAYERS` (the tree; the program model; the walk; what builds, queries, prints or checks a program). Modules of one layer may name each other. The edges come from the same module graph as `runtime-module-cycle`, so a name reached through a root re-export counts and test-gated code does not. The rule lists no exception: every climb fails. A module no layer names, a layer row naming no module, and a root glob are each reported, because each leaves part of the crate unjudged. Between the two crates cargo holds the direction; nothing else holds one inside a crate: the compiler accepts a type that names an expression |
| `axle_internal_lint` `hir-shape-free-fn-in-sema` | a question an HIR node or type answers alone is its method, not a free function of a sema crate. Counted: a function outside every `impl` that returns a value and takes nothing but `&` nodes or types. The count is held to a ceiling per crate, in both directions, so it only goes down |
| `axle_internal_lint` `bare-id` | an id or a position of the HIR is carried by its type: a field or a parameter named `class_id`, `field_index` or `fids` is never an integer, alone or in a collection. The kernels are outside it, since they number the nodes of a graph; so are the watermarks an allocator starts from (`next_…`) |
| `axle_internal_lint` `test-module-is-last` | an inline test module is the last item in its file, so the length gate is not measuring blind |
| `track_hardcoded_strings.sh` | informational literal tracking, supports the single-source-of-truth rules CONV-005…009 |
| `report_large_files.sh` | informational companion to `axle_internal_lint` `file-too-long` |

This table lists the shell gates under `tools/watchdogs/`; `CLAUDE.md`,
`ARCHITECTURE.md` and `CONVENTIONS.md` reference it rather than maintaining a
divergent subset.

**A gate is tested or it is decoration.** `tools/watchdogs/test_watchdogs.sh` runs each
covered gate against a fixture that must be **rejected** and one that must be
**accepted** (`tools/watchdogs/fixtures/<gate>/`).

```
gate (check_*.sh, or an axle_internal_lint pass)
   │
   ├─ fixtures/<gate>/bad…   must be REJECTED   (non-zero exit)
   └─ fixtures/<gate>/good   must be ACCEPTED   (zero exit)
   ▼
test_watchdogs.sh runs both; a gate with neither is decoration
```

The lint passes are tested the other way round:
`crates/7-dev/axle_internal_lint/tests/passes.rs` plants each shape as a source
string and asserts its finding count, so a rule that never fires fails there
rather than in CI.

Adding a gate means adding both; changing a gate's pattern means re-running the
harness, because the fixture is the only thing that distinguishes "this gate
found nothing" from "this gate looks for nothing".

That distinction is not academic: the raw-builder gate passed over a tree full
of violations — its pattern assumed `cg.mcg.builder.build_*` on one line, and
rustfmt splits long chains across three. A grep gate must be written against the
*formatted* shape of what it forbids, and the fixture is what proves it was.

That particular rule left for `axle_internal_lint`, where the spelling is not
part of the question; the ones that stay here are the ones whose subject *is*
the text.

Four shared files under `tools/watchdogs/lib/`, each documented in its own
header: `test_boundary.sh` computes the inline test **regions** a line-scanning
gate must exclude — regions, not a single "everything below the first test
module" line, because that model hid every production line written after a test
module from every gate at once; `regions.awk` is that same detector as one awk
program over the whole file list, so a gate pays one process rather than one per
file; `scan.sh` is the one-grep-per-gate walk they ride; and `signatures.sh`
joins each Rust `fn` signature onto one line for the gates that read a signature
rather than a body — rustfmt is free to break a signature across several, so a
pattern assuming one line looks for a shape the formatter need not emit.

That failure mode is the raw-builder gate's, and it is why the joining happens
before the match rather than in the pattern.

## What surrounds the suite

Not every script under `tools/` is a gate, and the two that are not are the
ones a reader of this page is most likely to go looking for:

- `tools/hooks/before_done.sh` is the session `Stop` hook. It runs `cargo fmt`
  and `axle_internal_lint` at the moment a turn is about to call its work
  finished — cheap checks a session gets wrong silently, timed to land where the
  claim is made.

  It also builds each changed `compile_pass` sample that states an exit code at
  `-O 0` with the allocation counter, and reports one whose allocations and
  releases differ. That step needs a debug `axle` already built.

  It is advisory by construction: it prints and exits 0, because a blocking hook
  a mid-refactor tree cannot satisfy wedges the session instead of correcting
  it.

  The lint builds into its own `target/hook`, never the shared `target/debug`:
  the hook fires while a session's `cargo test` may be running, and on Windows
  the lint executable it is running is a file that build cannot replace. The
  corpus-wide suites stay the deliberate act in
  [`CONTRIBUTING.md`](/CONTRIBUTING.md).
- `tools/scripts/ram_scratch.sh` prints a RAM-backed scratch directory for the
  compile-and-run corpus to point `TMPDIR` at, or prints **nothing** when the
  host has none — which is the normal answer, and how every way the shortcut
  can go wrong stays a silent fallback rather than a broken corpus: a missing
  `/dev/shm`, one mounted `noexec`, one too small for the artefacts.

## Limits / Uncabled

| Item | State | Where it would plug in |
|---|---|---|
| `check_platform_cross.sh` acceptance and rejection fixtures | Present: `fixtures/platform_cross/bin` is a `rustup`/`cargo` shim on `PATH` whose default toolchain has every cross target and whose pinned toolchain has none. `test_watchdogs.sh` runs the gate under it: a gate that probes rustup's default reaches the failing `cargo` shim, one that asks the build's toolchain reports SKIPPED. | — |
| `report_large_files.sh` and `track_hardcoded_strings.sh` | Informational: they print and are not a CI gate. | Promoting either to a gate needs a fixture pair and a CI line. |

## See also

- [`../../rules/CONVENTIONS.md`](/.claude/rules/CONVENTIONS.md) — each rule's
  `Enforcement:` line, the mapping the gates above hold
- [`doc-integrity.md`](doc-integrity.md) — `axle_doccheck`, the reading the
  documentation itself is held to
- [`pipeline.md`](pipeline.md) — the passes
  `check_pass_is_scheduled.sh` holds to a schedule row
- [`crate-layout.md`](crate-layout.md) — the layers
  `check_layers.sh` and `check_layer_declaration.sh` descend
- [`test-suite.md`](test-suite.md) — where a gate stops and a test starts.

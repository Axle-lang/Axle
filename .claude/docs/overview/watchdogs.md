# The watchdog suite — what each gate holds

The gates in `tools/watchdogs/`, and the harness that proves each one still
looks for something. The rule-to-mechanism mapping lives with the rules, in the
`Enforcement:` line each one carries in
[`CONVENTIONS.md`](../../rules/CONVENTIONS.md); this page is the list a reader
consults instead of `ls`.

Gates not tied to a single CONV. **Each one carries its own rationale in its
file header** — what it forbids, the bug that paid for it, and why it is
written the way it is. That is the copy to read and the copy to keep true;
this list exists so nothing is reachable only by `ls`.

| Gate | Holds |
|---|---|
| `axle_internal_lint` `unsupported-ratchet` | caps the `CodegenError::Unsupported` sites — each is a feature sema should have refused upstream with an E0xxx |
| `check_layers.sh` | R-01…R-09: every dependency edge descends |
| `check_l0_purity.sh` | R-09: the L0 kernels name no Axle domain type |
| `check_layer_declaration.sh` | R-07: every library `lib.rs` declares its layer and its dependencies, cross-checked against the manifest |
| `axle_internal_lint` `hir-read-outside-reading-surface` | `cg.hir` is reachable only from `hir_codegen/read/`, and so is any field of a `HirLocal` / `HirParameter` / `HirFunction` — the access-level half of CONV-001, anchored on the node's type rather than on how the value was obtained |
| `check_no_hir_stmt_walk_wildcard.sh` | a hand-rolled statement walk carries no `_` arm |
| `check_no_manual_full_hir_walk.sh` | and does not re-roll the visitor’s descent skeleton at all |
| `axle_internal_lint` `raw-builder-in-codegen` | every IR op goes through the kernel’s guarded `FnBuilder`, and the one file that hands it onward is the door that builds one |
| `axle_internal_lint` `raw-cond-br-outside-region` | every two-way branch in `axle_codegen` is opened by a kernel region, never written by hand |
| `axle_internal_lint` `address-space-outside-kernel` | codegen asks the kernel for a pointer type rather than naming the address space — it is a target fact, and a device default that is not zero would have to be found again at every site that spelled it |
| `axle_internal_lint` `raw-llvm-handle-in-codegen` | codegen names no `AsValueRef` / `AsTypeRef` / `llvm_sys` — the raw handle is where an `unsafe` block, its safety argument and its bounds guard get re-derived beside the kernel copy that already holds them |
| `axle_internal_lint` `synth-fn-outside-region` | a function the compiler invents is opened by `SynthFn` — which declares it `Internal` and restores the caller's insertion point, the step whose omission emits the caller's next instruction into the helper and still verifies |
| `axle_internal_lint` `inkwell-does-not-grow` | no codegen folder names `inkwell` at all. The back end reaches LLVM through the kernel, so `inkwell` is absent from its manifest and a file naming it does not compile — what this holds is the import somebody adds back together with the manifest line that would make it build. Counted as **mentions**, not distinct types |
| `axle_internal_lint` `panicking-downcast` | no panicking inkwell downcast in codegen production |
| `axle_internal_lint` `object-emit-outside-door` | one place calls `TargetMachine::write_to_file`, and it verifies first |
| `axle_internal_lint` `lld-reached-outside-door` | one place calls LLD, and it is the kernel's door — reaching the shim directly skips the poison flag that stops a link running on state LLD declared spent, and spawning a linker again puts `lld-link` back on the user's `PATH` |
| `axle_internal_lint` `bulk-write-outside-facade` | a bulk write drops the value caches it invalidates, because that duty belongs to the write |
| `check_no_local_id_in_metadata_label.sh` | a TBAA label is built from a name, never from an id that is minted per module |
| `axle_internal_lint` rule `dead-ssot-entry` | every `pub` entry of `axle_codegen`'s two SSOT tables — `labels.rs` and `error/msg/` — is named by a call site. They are `pub` items in `pub` modules, so `dead_code` never looks at them: when the last reader goes, the entry stays and the next reader of the table believes it describes a live emission path. A self-test beside the entry does not count as a reader. A rule of code rather than a gate of text: it reads the declarations off the syntax tree, so a `#[cfg(test)]` const is not a table entry |
| `check_hash_seed_before_use.sh` | the hash seed is stored in `main`’s prologue, before anything reads it |
| `check_pass_is_scheduled.sh` | a sema pass is a row of a pass table, not a statement in the driver |
| `check_agent_names_are_unique.sh` | every agent file under `.claude/agents/` declares a `name:` no other one declares. The name is the identity and the folders are organisation, so a duplicate resolves by read order and one of the two becomes unreachable — silently, because nothing at load time reports it and nothing says which of the two answered |
| `axle_internal_lint` `visibility-resolved-twice` | one resolver turns a rung into a verdict, so a field and a method cannot answer differently |
| `axle_internal_lint` `subject-has-no-producer` | every decision `Subject` is filed by at least one pass |
| `check_release_filed_through_one_door.sh` | a release is granted only against a backing whose origin one door stated |
| `check_platform_cross.sh` | the platform-bearing crates `cargo check` at each of the two triples the gate names — `x86_64-pc-windows-gnu` and `x86_64-unknown-linux-gnu` — so an OS-specific import outside a seam fails the gate rather than the other platform. It also reads the triple out of the `stdlib.bc` / `runtime.bc` each build script wrote for that target and fails when it is not the target's: the build script runs on the host, and a blob compiled for the host is embedded in a compiler for another platform. It answers from a compiler run rather than a parse, so a triple `rustup` has not installed is reported as a skip and never counted as checked; under `AXLE_GATE_STRICT` that skip is itself the finding, because on a machine meant to answer the question the unread arm is the whole risk |
| `axle_internal_lint` `std-in-runtime-leaf` | the runtime leaf names no `std` OS entry point — one undefined `std` symbol in its object pulls `std`'s whole codegen unit into every compiled program, and no size check sees it, because the floor is all-or-nothing |
| `check_no_raw_ptr_outside_unsafe.sh` | every `as ptr` in the `.axle` surface sits inside `unsafe` |
| `check_no_native_keyword.sh` | the C boundary has one spelling, `extern "<abi>"` — never `native fn` |
| `axle_doccheck` `stale-inventory` | each area's `tree.md` module inventory is generated from the tree, and says so in line counts (production for a Rust tree, raw for the `.axle` surface) |
| `check_no_raw_newline_in_string.sh` | no `"…"` literal spans a line break — its content would be the checkout’s, not the author’s |
| `check_no_split_backtick_in_doc.sh` | no `` `…` `` span in a doc comment spans a line break — a span names a token, and a break inside one means the token was typed instead of named; a ``` fence is the exemption |
| `axle_internal_lint` `env-read-is-not-primed` | every environment read happens before a second thread exists |
| `check_facade_delegates.sh` | a stateless façade class delegates rather than re-declaring an FFI symbol |
| `axle_internal_lint` `single-libc-binding` | one `@link(symbol = …)` per libc symbol, under `ffi/` |
| `axle_internal_lint` `vestigial-handle` | a `handle : i64` field only lives on a real handle class |
| `check_handle_release_is_compiler_owned.sh` | a handle class’s registration is released by `__release`, once, by the compiler — never by the idempotent `close()` |
| `check_staticlib_set_is_complete.sh` | a build line that assembles the Axle archives names every stem `abi::libraries` declares — a job that links programs with two of three fails at `RuntimeLibNotFound` |
| `check_staticlib_toolchain_is_pinned.sh` | the archives on disk carry the toolchain their directory pins — the ordinary profiles `rust-toolchain.toml`'s, `release-libs` the nightly `tools/build-libs.sh` names. Cargo calls a pre-bump archive fresh, and a mixed set still links, so nothing else notices that every program is linking code the tree no longer holds |
| `check_toolchain_llvm_matches.sh` | the `rust-toolchain.toml` pin, the dated nightly `tools/build-libs.sh` names, and the LLVM `axle_codegen` links all carry one major — a divergence still links (the archives carry native COFF beside their bitcode) and only stops cross-language LTO, silently |
| `check_program_tables_pushed_through_one_door.sh` | `HirProgram::{functions,types,globals}` grow only through `push_*`, which mints the id from the table length — the append-only half of CONV-027. A direct `.push` on the `pub` field is the one write that can compute its own id and shift a slot every consumer has indexed |
| `axle_internal_lint` `test-module-is-last` | an inline test module is the last item in its file, so the length gate is not measuring blind |
| `track_hardcoded_strings.sh` | informational literal tracking, supports §2 |
| `report_large_files.sh` | informational companion to `axle_internal_lint` `file-too-long` |

This table is the **authoritative** list of watchdogs; `CLAUDE.md`,
`ARCHITECTURE.md` and `CONVENTIONS.md` reference it rather than maintaining a
divergent subset.

**A gate is tested or it is decoration.** `tools/watchdogs/test_watchdogs.sh` runs each
covered gate against a fixture that must be **rejected** and one that must be
**accepted** (`tools/watchdogs/fixtures/<gate>/`). Adding a gate means adding both;
changing a gate's pattern means re-running the harness, because the fixture is
the only thing that distinguishes "this gate found nothing" from "this gate
looks for nothing". That distinction is not academic: the raw-builder gate
passed for months over 68 violations — its pattern assumed
`cg.mcg.builder.build_*` on one line, and rustfmt splits long chains across
three. A grep gate must be written against the *formatted* shape of what it
forbids, and the fixture is what proves it was. That particular rule left for
`axle_internal_lint`, where the spelling is not part of the question; the ones
that stay here are the ones whose subject *is* the text.

Three shared helpers under `tools/watchdogs/lib/`, each documented in its own
header: `test_boundary.sh` computes the inline test **regions** a
line-scanning gate must exclude — regions, not a single "everything below
the first test module" line, because that model hid 1832 production lines
across 34 files from every gate at once; `scan.sh` is the one-grep-per-gate
walk they ride; and `signatures.sh` joins each Rust `fn` signature onto one
line for the gates that read a signature rather than a body — rustfmt is free
to break a signature across several, so a pattern assuming one line looks for a
shape the formatter need not emit. That failure mode is the raw-builder gate's,
and it is why the joining happens before the match rather than in the pattern.

## What surrounds the suite

Not every script under `tools/` is a gate, and the two that are not are the
ones a reader of this page is most likely to go looking for:

- `tools/hooks/before_done.sh` is the session `Stop` hook. It runs `cargo fmt`
  and `axle_internal_lint` at the moment a turn is about to call its work
  finished — cheap checks a session gets wrong silently, timed to land where
  the claim is made. It is advisory by construction: it prints and exits 0,
  because a blocking hook a mid-refactor tree cannot satisfy wedges the session
  instead of correcting it. The lint builds into its own `target/hook`, never
  the shared `target/debug`: the hook fires while a session's `cargo test` may
  be running, and on Windows the lint executable it is running is a file that
  build cannot replace. The corpus-wide suites stay the deliberate act in
  [`CONTRIBUTING.md`](../../../CONTRIBUTING.md).
- `tools/ram_scratch.sh` prints a RAM-backed scratch directory for the
  compile-and-run corpus to point `TMPDIR` at, or prints **nothing** when the
  host has none — which is the normal answer, and how every way the shortcut
  can go wrong stays a silent fallback rather than a broken corpus: a missing
  `/dev/shm`, one mounted `noexec`, one too small for the artefacts.

## See also

- [`../../rules/CONVENTIONS.md`](../../rules/CONVENTIONS.md) — each rule's
  `Enforcement:` line, the mapping the gates above hold
- [`doc-integrity.md`](doc-integrity.md) — `axle_doccheck`, the reading the
  documentation itself is held to
- [`../overview/pipeline.md`](pipeline.md) — the passes
  `check_pass_is_scheduled.sh` holds to a schedule row
- [`../overview/crate-layout.md`](crate-layout.md) — the layers
  `check_layers.sh` and `check_layer_declaration.sh` descend

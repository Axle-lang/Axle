---
name: axle-guide-build
description: "How to build, rebuild, test and release the Axle compiler — the LLVM 21 prerequisite, the four staticlibs that nothing builds for you, inspecting any pipeline stage with `--emit`, the compile-and-run integration corpus, the shipped-library build script, the release flow (version bump, CHANGELOG, README badge, tag), and the stale-artifact traps that make a green tree lie. Load when a build, link, test or release step fails or when quoting what ships."
---

# Axle — build, test, release

## Build

```bash
export LLVM_SYS_211_PREFIX=/usr/lib/llvm-21          # Linux
export LLVM_SYS_211_PREFIX=$(brew --prefix llvm@21)  # macOS

# The four staticlibs are separate targets: nothing builds them for you.
cargo build -p axle_stdlib -p axle_runtime -p axle_tls -p axle_reactor
```

- @docs/internal/overview/crate-layout.md — the workspace the commands above address.

## Inspect any stage

```bash
cargo run -p axle_cli -- build file.axle --emit={ast,hir,llvm,llvm-raw,bitcode,asm,object,header,binary}
cargo run -p axle_cli -- build file.axle --timings
```

- @docs/internal/overview/introspection.md — the introspection surface: what each dump shows, and the decision-journal tools that answer *why* a pass did or did not fire.
- @docs/internal/codegen/binary/linker.md — how the binary is produced, and the in-process linker path.

## Test

```bash
cargo test --workspace                            # includes axle_doccheck + axle_internal_lint
cargo test -p axle_cli --test integration         # compile-AND-run corpus
cargo test -p axle_cli --test integration -- --ignored   # the whole-corpus sweeps (slow)
cargo test -p axle_cli --test integration -- <sample_name>
bash tools/watchdogs/test_watchdogs.sh
```

The integration corpus is the anti-double-free tripwire: a double free shows up
as a wrong exit code or a segfault, not as a failing assertion.

- @docs/internal/overview/watchdogs.md — what each gate holds, and the harness that proves a gate still looks for something.
- @docs/internal/overview/doc-integrity.md — the documentation gate and the exception file it reads.

## Stale artifacts — the usual clean-tree failure

- `RuntimeLibNotFound` — the compiler passes **four** archives on every link line and refuses to run without any of them. `cargo test -p axle_cli` builds none: run the four-target line first.
- Tests green against behaviour you removed — an archive from before a toolchain bump. The four are separate targets, so a partial rebuild leaves a mixed, still-linkable set.
- Phantom undefined symbol or declare-only after a stdlib edit — the CLI embeds the stdlib bitcode at build time: rebuild `-p axle_cli`, not just `-p axle_stdlib`.
- A stale `deps/` copy of the runtime archive is searched before the fresh one, so the integration test can link an old runtime.
- An `axle_rt_*` link failure — a stale runtime staticlib: `cargo build -p axle_runtime`.
- "Only one failure" — `cargo test` stops at the first failing crate: `--no-fail-fast` before trusting the count.
- The MCP server runs the **release** binary: a debug rebuild leaves it answering with the previous compiler.

## Shipped libraries are a different build

```bash
tools/scripts/build-libs.sh
```

It carries the dated nightly and the `-Zbuild-std` recipe that recompiles std
without its panic reporter. A plain `cargo build` keeps panic messages, so a
locally built compiler links binaries an order of magnitude larger than what
ships. Build with this script before quoting a binary size.

## Release

A version bump in the root `Cargo.toml` drives the `v$VERSION` tag and the
release pipeline. It lands together with a matching `CHANGELOG.md` entry and the
version badge in `README.md` — nothing derives that badge from the manifest, so
it is true only because the bump carries it.

The CHANGELOG is written for people who *use* the language, under Keep a
Changelog headings: **Added**, **Breaking**, **Changed**, **Fixed**. Internal
refactors, kernel plumbing, CI and test churn stay out of every release text.
Each heading carries the release name (`## [X.Y.Z] - DATE — Name`), repeated on
the first line of the tag message.

- @docs/internal/overview/releases.md — the tag shape, the release name every changelog heading carries, and the tag message template.
- @.claude/roadmap/README.md — where release-adjacent open work is recorded.

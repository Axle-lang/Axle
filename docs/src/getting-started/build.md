---
title: "Build the compiler"
description: "Build the Axle compiler from source: workspace layout, LLVM 21 prerequisites and the cargo commands for hacking on the toolchain itself."
tags: ["build", "from-source", "llvm", "contributing"]
---

# Build the compiler

For everyday use, install the pre-built `axle` binary —
see [Install the compiler](./install.md). This page is for
**hacking on the compiler itself**: building the workspace from
source, running the full test suite, iterating on a patch.

The Axle compiler is a Rust workspace. Its `rust-toolchain.toml` pins
the toolchain — rustup installs and uses it automatically — and
`axle_codegen` links **LLVM 21.1.8**, so the LLVM you install must be
that major.

This page covers:

- the LLVM prerequisites per platform;
- the two cargo commands you will run constantly (build, test);
- the lint gate CI applies;
- what a source checkout builds that a plain `cargo build` does not.

## Prerequisites

### Linux (Ubuntu / Debian)

```bash
sudo apt-get install -y \
    llvm-21 llvm-21-dev \
    lld-21 liblld-21-dev clang-21 build-essential pkg-config
export LLVM_SYS_211_PREFIX=/usr/lib/llvm-21
```

### macOS

```bash
brew install llvm@21
export LLVM_SYS_211_PREFIX=$(brew --prefix llvm@21)
```

### Windows

Download the official `clang+llvm-21.1.8-x86_64-pc-windows-msvc.tar.xz`
release and set `LLVM_SYS_211_PREFIX` to its extracted root. The LLVM 21
Windows libraries are built against the static CRT (`/MT`), so the build needs
a `+crt-static` rustflag.

No libxml2 is needed, even though that release names one: the build supplies
the empty `libxml2s.lib` `llvm-config --system-libs` asks for, and the compiler
links LLD with LLVM's no-libxml2 manifest merger. The full, reproducible
Windows setup — including the
`.cargo/config.toml` and the Windows SDK `-L native=` paths — is documented in
[`SETUP-WINDOWS.md`](https://gitlab.com/axle-lang/axle/-/blob/main/SETUP-WINDOWS.md).

### Rust

```bash
curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh
```

Installing rustup is enough: the repository's `rust-toolchain.toml`
selects `1.94.1`, and rustup fetches it on the first build — no
`rustup default` needed.

## Build the workspace

```bash
git clone https://gitlab.com/axle-lang/axle.git
cd axle
cargo build --workspace --release
```

The `axle` driver lands at `target/release/axle` (or
`target\release\axle.exe` on Windows). Drop it on your `PATH` or
invoke it directly via the full path.

**The shipped runtime archives are built differently.** The compiler
links four static libraries into every program (`axle_stdlib`,
`axle_runtime`, `axle_tls`, `axle_reactor`), and
`cargo build --workspace --release` does produce them — so a
from-source build works. What it does *not* produce is the archives
that ship: `tools/build-libs.sh` builds those on a pinned nightly with
`-Zbuild-std`, stripping `std`'s panic reporter. The `cargo`-built
archives keep panic messages, so a locally built binary links larger
than a released one. Run `tools/build-libs.sh` before quoting a binary
size.

## Run the test suite

```bash
cargo test --workspace --release
```

`cargo-nextest` is a faster drop-in if you prefer:

```bash
cargo install --locked cargo-nextest
cargo nextest run --workspace
```

## Lint

```bash
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
```

Both run in CI on every MR; running them locally before pushing
keeps your pipeline green.

## Limitations

- **Two toolchains, one LLVM.** `rust-toolchain.toml` pins the channel
  that builds the compiler, the LSP and the tests. The four staticlibs
  the compiler links into every Axle program are built separately, by the
  dated nightly `tools/build-libs.sh` names, because `-Zbuild-std` is
  nightly-only. Both must share LLVM 21.1.8, or the archives' bitcode
  stops being readable by the final link.
- **A dev-tree archive is not the shipped one.** A plain `cargo build`
  produces staticlibs that keep the panic reporter; `tools/build-libs.sh`
  is the recipe the packages ship, and it is what to build with before
  quoting anything about a produced binary's size.
- **`cargo build --workspace` builds the archives; `cargo build -p
  axle_cli` does not.** The compiler passes all four on every link line
  and refuses to run without any of them, so build the workspace (or name
  the four crates) before running anything that links a program.

## What's next

- The CLI subcommands are the same whether you installed via apt
  or built from source — see
  [Install → CLI subcommands](./install.md#cli-subcommands).
- The compiler's internal architecture (the analyses it runs and
  the lowering it performs) is summarised user-side in
  [Compiler internals](../internals/README.md).

## See also

- [Install the compiler](./install.md) — the apt / Docker path
  for everyday use.
- [Hello, Axle](./hello.md) — your first end-to-end build.
- [Concept index](../language/concept-index.md) — every Axle concept on
  one page.

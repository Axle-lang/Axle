---
title: "Build the compiler"
description: "Build the Axle compiler from source: workspace layout, LLVM 18 prerequisites and the cargo commands for hacking on the toolchain itself."
tags: ["build", "from-source", "llvm", "contributing"]
---

# Build the compiler

For everyday use, install the pre-built `axle` binary —
see [Install the compiler](./install.md). This page is for
**hacking on the compiler itself**: building the workspace from
source, running the full test suite, iterating on a patch.

The Axle compiler is a Rust workspace. To build from source you
need a recent stable Rust toolchain and LLVM 18.

## Prerequisites

### Linux (Ubuntu / Debian)

```bash
sudo apt-get install -y \
    llvm-18 llvm-18-dev \
    lld-18 clang-18 build-essential pkg-config
export LLVM_SYS_181_PREFIX=/usr/lib/llvm-18
```

### macOS

```bash
brew install llvm@18
export LLVM_SYS_181_PREFIX=$(brew --prefix llvm@18)
```

### Windows

Install [LLVM 18](https://releases.llvm.org/) (the binary
distribution from llvm.org or `winget install LLVM.LLVM`), then
make sure `clang.exe` and `lld.exe` are on `PATH`. The bundled
build script picks them up automatically.

### Rust

```bash
curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh
rustup default stable
```

## Build the workspace

```bash
git clone https://gitlab.com/axle-lang/axle.git
cd axle
cargo build --workspace --release
```

The `axle` driver lands at `target/release/axle` (or
`target\release\axle.exe` on Windows). Drop it on your `PATH` or
invoke it directly via the full path.

## Run the test suite

```bash
cargo test --workspace --release
```

The release-mode build takes a few minutes the first time (LLVM
static link), then the incremental rebuilds are seconds.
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

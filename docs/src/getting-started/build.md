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

The Axle compiler is a Rust workspace. To build from source you
need a recent stable Rust toolchain and LLVM 21.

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

Two more pieces come from that release not bundling libxml2: a zero-byte
`libxml2s.lib` stub for `llvm-config --system-libs`, and a **real** static
libxml2 (`vcpkg install libxml2:x64-windows-static`) because the compiler links
LLD in — which is what lets a compiled program need no `lld-link.exe` on the
`PATH`. The full, reproducible Windows setup — including the
`.cargo/config.toml` and the Windows SDK `-L native=` paths — is documented in
[`SETUP-WINDOWS.md`](https://gitlab.com/axle-lang/axle/-/blob/main/SETUP-WINDOWS.md).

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

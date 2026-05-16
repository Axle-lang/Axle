# Install & build the compiler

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

## Build the compiler

```bash
git clone https://gitlab.com/axle-lang/axle.git
cd axle
cargo build --workspace --release
```

The `axle` driver lands at `target/release/axle` (or
`target\release\axle.exe` on Windows).

## CLI subcommands

```text
axle build  <input>         Compile to a native binary
axle run    <input>         Compile + run
axle check  <input>         Type-check only, no codegen
axle bench  <input>         Compile + benchmark (with --compare cpp,rust)
axle profile <input>        Emit a perf flamegraph SVG (Linux only)
```

See `axle <subcommand> --help` for the full option list. The
build subcommand notably accepts `--emit {binary,llvm,bitcode,asm,object,hir,ast}`
and `-O 0..3` for the LLVM optimisation level.

## Running the test suite

```bash
cargo test --workspace --release
```

## What's next

- Write your first program — [Hello, Axle](./hello.md).
- Browse the [Language tour](./language/tour.md).
- When you need a specific stdlib symbol, the
  [API reference](./stdlib/reference/README.md) is auto-generated
  from the canonical `.axle` source files.

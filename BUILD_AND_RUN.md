# Build and run an Axle program

The `axle` CLI compiles a `.axle` source straight to a native binary (LLVM 21 →
object → `lld`). There is no intermediate `lli` / `.ll` interpreter step.

```bash
# Compile to a native executable, then run it
cargo run -p axle_cli -- build tests/samples/compile_pass/hello.axle -o hello
./hello

# Check only (lex + parse + sema, no codegen)
cargo run -p axle_cli -- check tests/samples/compile_pass/hello.axle

# Inspect an intermediate artefact instead of a binary
cargo run -p axle_cli -- build tests/samples/compile_pass/hello.axle --emit llvm -o hello.ll

# Count allocations against releases when the program exits
cargo run -p axle_cli -- build tests/samples/compile_pass/hello.axle --alloc-stats -o hello
```

A program of more than one file is a project (`axle new`, then `axle run` inside
it): see [`docs/public/getting-started/projects.md`](docs/public/getting-started/projects.md).

The compiler links four static archives into every binary, and nothing builds
them for you:

```bash
cargo build -p axle_stdlib -p axle_runtime -p axle_tls -p axle_reactor
```

Toolchain setup (LLVM 21, `LLVM_SYS_211_PREFIX`, `lld`) lives in
[`docs/public/getting-started/build.md`](docs/public/getting-started/build.md) and
[`README.md`](README.md); Windows specifics in
[`SETUP-WINDOWS.md`](SETUP-WINDOWS.md).

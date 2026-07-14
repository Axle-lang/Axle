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
```

Toolchain setup (LLVM 21, `LLVM_SYS_211_PREFIX`, `lld`) lives in
[`docs/src/getting-started/build.md`](docs/src/getting-started/build.md) and
[`README.md`](README.md); Windows specifics in
[`SETUP-WINDOWS.md`](SETUP-WINDOWS.md).
